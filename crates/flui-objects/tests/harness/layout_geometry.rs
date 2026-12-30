//! Rows of layout geometry: each table mounts one layout render object over
//! leaves of known sizes and asserts every child's offset and size, and the
//! box's own size, for each value of each option the object takes.
//!
//! The expected numbers follow Flutter 3.50.1's algorithm for the same render
//! object (`RenderPositionedBox`, `RenderFlex`, `RenderStack`, `RenderWrap`,
//! `RenderFittedBox` with `applyBoxFit`, `RenderFlow`,
//! `RenderTable`, `RenderOverflowBar`, the intrinsic, overflow and custom
//! layout boxes, …), and each case's comment gives the formula it comes from.
//! A table collects every mismatching case before it fails, so one broken
//! option does not hide the others.

#![expect(
    clippy::type_complexity,
    reason = "a table's row type is its columns, written once over the array it types"
)]

use std::any::Any;
use std::fmt::Debug;
use std::rc::Rc;

use super::SizedBaselineProbe;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, EdgeInsets, Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    AspectRatioFactor, CrossAxisAlignment, FractionFactor, MainAxisAlignment, MainAxisSize,
    OverflowBarAlignment, OverflowBoxFit, RenderAlign, RenderAspectRatio, RenderBaseline,
    RenderColoredBox, RenderConstrainedBox, RenderConstrainedOverflowBox,
    RenderConstraintsTransformBox, RenderCustomMultiChildLayoutBox,
    RenderCustomSingleChildLayoutBox, RenderFittedBox, RenderFlex, RenderFlow,
    RenderFractionalTranslation, RenderFractionallySizedBox, RenderIndexedStack,
    RenderIntrinsicHeight, RenderIntrinsicWidth, RenderLimitedBox, RenderOverflowBar,
    RenderPadding, RenderRotatedBox, RenderSizedOverflowBox, RenderStack, RenderTable,
    RenderTransform, RenderWrap, StackFit, TrackSize, TranslationFraction, VerticalDirection,
    WrapAlignment, WrapCrossAlignment,
};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::delegates::{
    FlowDelegate, FlowPaintingContext, MultiChildLayoutContext, MultiChildLayoutDelegate,
    SingleChildLayoutDelegate,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{
    BoxParentData, FlexFit, FlexParentData, MultiChildLayoutParentData, StackParentData,
    TableCellParentData, TableCellVerticalAlignment,
};
use flui_rendering::testing::{BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{RenderBox, TextBaseline};

const INF: f64 = f64::INFINITY;

/// The mismatches a table found, each named by its case.
#[derive(Default)]
struct Mismatches(Vec<String>);

impl Mismatches {
    fn check<T: PartialEq + Debug>(&mut self, case: &str, what: &str, actual: T, expected: T) {
        if actual != expected {
            self.0.push(format!(
                "{case}: {what} is {actual:?}, expected {expected:?}"
            ));
        }
    }

    /// Compares a point a 4×4 float matrix produced, which a quarter turn
    /// leaves with residue of a few millionths on its zeroed axis.
    fn check_point(&mut self, case: &str, what: &str, actual: (f64, f64), expected: (f64, f64)) {
        if (actual.0 - expected.0).abs() > 1e-4 || (actual.1 - expected.1).abs() > 1e-4 {
            self.0.push(format!(
                "{case}: {what} is {actual:?}, expected {expected:?}"
            ));
        }
    }

    fn assert_none(self, table: &str) {
        assert!(
            self.0.is_empty(),
            "{table}: {} mismatches:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

fn leaf(width: f64, height: f64) -> TreeNode {
    box_node(RenderColoredBox::red(width, height))
}

const LABELS: [&str; 6] = ["c0", "c1", "c2", "c3", "c4", "c5"];

/// Mounts `parent` over `children`, labelled `c0`, `c1`, … in order.
fn over(parent: TreeNode, children: Vec<TreeNode>) -> TreeNode {
    children
        .into_iter()
        .zip(LABELS)
        .fold(parent, |parent, (child, label)| {
            parent.child(child.label(label))
        })
}

fn frame(root: TreeNode, constraints: BoxConstraints) -> FrameRun {
    RenderTester::mount(root)
        .with_constraints(constraints)
        .run_frame()
}

/// The offset and size of each child, in label order.
fn placements(run: &FrameRun, count: usize) -> Vec<(Offset, Size)> {
    LABELS[..count]
        .iter()
        .map(|label| {
            let id = run.id(label);
            (run.offset(id), run.box_geometry(id))
        })
        .collect()
}

fn placed(x: f64, y: f64, width: f64, height: f64) -> (Offset, Size) {
    (Offset::new(x, y), Size::new(width, height))
}

/// Where the child's top-left and bottom-right corners land in the root's
/// coordinates, through every paint transform between them.
fn mapped_corners(run: &FrameRun, child: &str) -> [(f64, f64); 2] {
    let id = run.id(child);
    let size = run.box_geometry(id);
    let transform = run
        .owner()
        .transform_to(id, run.root())
        .expect("the child is a descendant of the root");
    [
        transform.transform_point(0.0, 0.0),
        transform.transform_point(size.width, size.height),
    ]
}

const NINE_ALIGNMENTS: [(&str, Alignment); 9] = [
    ("top left", Alignment::TOP_LEFT),
    ("top center", Alignment::TOP_CENTER),
    ("top right", Alignment::TOP_RIGHT),
    ("center left", Alignment::CENTER_LEFT),
    ("center", Alignment::CENTER),
    ("center right", Alignment::CENTER_RIGHT),
    ("bottom left", Alignment::BOTTOM_LEFT),
    ("bottom center", Alignment::BOTTOM_CENTER),
    ("bottom right", Alignment::BOTTOM_RIGHT),
];

/// `Alignment.alongOffset(free)`: `free/2 + alignment·free/2` on each axis.
fn along(alignment: Alignment, free: Size) -> Offset {
    Offset::new(
        free.width / 2.0 * (1.0 + alignment.x),
        free.height / 2.0 * (1.0 + alignment.y),
    )
}

// ============================================================================
// RenderAlign
// ============================================================================

/// `RenderPositionedBox.performLayout`: under bounded constraints and no
/// factor the box takes `constraints.biggest`, and the child, laid out under
/// the loosened constraints, sits at `alignment.alongOffset(size - child)`.
pub(super) fn harness_align_places_its_child_at_each_of_nine_alignments() {
    let mut mismatches = Mismatches::default();
    for (name, alignment) in NINE_ALIGNMENTS {
        let run = frame(
            over(
                box_node(Mounted::new(RenderAlign::new(alignment))),
                vec![leaf(40.0, 20.0)],
            ),
            BoxConstraints::tight(Size::new(100.0, 100.0)),
        );
        // free = (100 − 40, 100 − 20) = (60, 80)
        let expected = along(alignment, Size::new(60.0, 80.0));
        mismatches.check(
            name,
            "box size",
            run.box_geometry(run.root()),
            Size::new(100.0, 100.0),
        );
        mismatches.check(
            name,
            "child",
            placements(&run, 1)[0],
            (expected, Size::new(40.0, 20.0)),
        );
    }
    mismatches.assert_none("align alignments");
}

/// `RenderPositionedBox.performLayout`: an axis shrink-wraps when it has a
/// factor or is unbounded, to `child · (factor ?? 1)`, and the result is
/// `constraints.constrain`ed; an axis that does neither takes the maximum.
pub(super) fn harness_align_factors_size_the_box_from_its_child() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, RenderAlign, BoxConstraints, Size, Offset); 7] = [
        (
            // width 40·2 = 80; height bounded, no factor → 200;
            // child at ((80−40)/2, (200−20)/2)
            "width factor 2",
            RenderAlign::new(Alignment::CENTER).with_width_factor(2.0),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(80.0, 200.0),
            Offset::new(20.0, 90.0),
        ),
        (
            // width 200; height 20·1.5 = 30; child at (80, 5)
            "height factor 1.5",
            RenderAlign::new(Alignment::CENTER).with_height_factor(1.5),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(200.0, 30.0),
            Offset::new(80.0, 5.0),
        ),
        (
            // (40·0.5, 20·0.5) = (20, 10): smaller than the child, which
            // overflows centred at ((20−40)/2, (10−20)/2)
            "both factors 0.5",
            RenderAlign::new(Alignment::CENTER)
                .with_width_factor(0.5)
                .with_height_factor(0.5),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(20.0, 10.0),
            Offset::new(-10.0, -5.0),
        ),
        (
            // both axes unbounded → shrink-wrap to the child
            "unbounded, no factor",
            RenderAlign::new(Alignment::BOTTOM_RIGHT),
            BoxConstraints::new(0.0, INF, 0.0, INF),
            Size::new(40.0, 20.0),
            Offset::ZERO,
        ),
        (
            // width unbounded → 40; height factor 3 → 60;
            // bottom-right: (0, 60 − 20)
            "unbounded width, height factor 3",
            RenderAlign::new(Alignment::BOTTOM_RIGHT).with_height_factor(3.0),
            BoxConstraints::new(0.0, INF, 0.0, 200.0),
            Size::new(40.0, 60.0),
            Offset::new(0.0, 40.0),
        ),
        (
            // unbounded width with a factor still multiplies: 40·1.5 = 60;
            // height bounded → 100; top-left
            "unbounded width, width factor 1.5",
            RenderAlign::new(Alignment::TOP_LEFT).with_width_factor(1.5),
            BoxConstraints::new(0.0, INF, 0.0, 100.0),
            Size::new(60.0, 100.0),
            Offset::ZERO,
        ),
        (
            // 40·0.5 = 20 is below min width 100, so constrain → 100;
            // child at ((100−40)/2, (200−20)/2)
            "factor below the minimum",
            RenderAlign::new(Alignment::CENTER).with_width_factor(0.5),
            BoxConstraints::new(100.0, 200.0, 100.0, 200.0),
            Size::new(100.0, 200.0),
            Offset::new(30.0, 90.0),
        ),
    ];
    for (name, align, constraints, size, offset) in cases {
        let run = frame(
            over(box_node(Mounted::new(align)), vec![leaf(40.0, 20.0)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(
            name,
            "child",
            placements(&run, 1)[0],
            (offset, Size::new(40.0, 20.0)),
        );
    }
    mismatches.assert_none("align factors");
}

// ============================================================================
// RenderFlex
// ============================================================================

/// A flex child: its preferred size and, for a flexible one, its parent data.
type FlexChild = (f64, f64, Option<FlexParentData>);

fn flex_children(children: &[FlexChild]) -> Vec<TreeNode> {
    children
        .iter()
        .map(|&(width, height, ref data)| match data {
            Some(data) => leaf(width, height).with_flex_parent_data(data.clone()),
            None => leaf(width, height),
        })
        .collect()
}

/// The six main-axis alignments.
const MAIN_AXIS_ALIGNMENTS: [MainAxisAlignment; 6] = [
    MainAxisAlignment::Start,
    MainAxisAlignment::End,
    MainAxisAlignment::Center,
    MainAxisAlignment::SpaceBetween,
    MainAxisAlignment::SpaceAround,
    MainAxisAlignment::SpaceEvenly,
];

/// Leading space and space between children in `RenderFlex.performLayout`
/// for `free` space over `count` children (Flutter's
/// `MainAxisAlignment._distributeSpace`): start (0, 0), end (free, 0),
/// center (free/2, 0), spaceBetween (0, free/(n−1)), spaceAround
/// (free/2n, free/n), spaceEvenly (free/(n+1), free/(n+1)). `spacing` is
/// then added to every between-space.
fn distributed(alignment: MainAxisAlignment, free: f64, count: usize) -> (f64, f64) {
    let n = count as f64;
    match alignment {
        MainAxisAlignment::Start => (0.0, 0.0),
        MainAxisAlignment::End => (free, 0.0),
        MainAxisAlignment::Center => (free / 2.0, 0.0),
        MainAxisAlignment::SpaceBetween => (0.0, free / (n - 1.0)),
        MainAxisAlignment::SpaceAround => (free / n / 2.0, free / n),
        MainAxisAlignment::SpaceEvenly => (free / (n + 1.0), free / (n + 1.0)),
        _ => unreachable!("the table names only the six alignments"),
    }
}

/// Every main-axis alignment, without and with `spacing`, in a row read
/// left-to-right and right-to-left and a column read down and up.
///
/// Children are 20, 30 and 30 along the main axis in a 200-long box, so the
/// free space is 200 − 80 = 120 (96 with `spacing` 12, which takes 2·12),
/// divisible by every count the alignments divide by. A child's main
/// position is `leading + Σ(previous extents) + i·(between + spacing)`
/// from the start edge; right-to-left and upward flexes start at the far
/// edge, so their position is `200 − that − extent`.
pub(super) fn harness_flex_main_axis_alignment_distributes_free_space() {
    let mut mismatches = Mismatches::default();
    let extents = [20.0, 30.0, 30.0];
    for alignment in MAIN_AXIS_ALIGNMENTS {
        for spacing in [0.0, 12.0] {
            let free = 200.0 - 80.0 - 2.0 * spacing;
            let (leading, between) = distributed(alignment, free, 3);
            let mut cursor = leading;
            let from_start: Vec<f64> = extents
                .iter()
                .map(|extent| {
                    let at = cursor;
                    cursor += extent + between + spacing;
                    at
                })
                .collect();
            for (reading, reversed) in [("ltr/down", false), ("rtl/up", true)] {
                let main = |i: usize| {
                    if reversed {
                        200.0 - from_start[i] - extents[i]
                    } else {
                        from_start[i]
                    }
                };
                let row = Mounted::new(
                    RenderFlex::row()
                        .with_main_axis_alignment(alignment)
                        .with_cross_axis_alignment(CrossAxisAlignment::Start)
                        .with_spacing(spacing)
                        .with_text_direction(if reversed {
                            TextDirection::Rtl
                        } else {
                            TextDirection::Ltr
                        }),
                );
                let run = frame(
                    over(
                        box_node(row),
                        extents.iter().map(|&w| leaf(w, 10.0)).collect(),
                    ),
                    BoxConstraints::tight(Size::new(200.0, 100.0)),
                );
                let case = format!("row {alignment:?} spacing {spacing} {reading}");
                let expected: Vec<_> = (0..3)
                    .map(|i| placed(main(i), 0.0, extents[i], 10.0))
                    .collect();
                mismatches.check(&case, "children", placements(&run, 3), expected);

                let column = Mounted::new(
                    RenderFlex::column()
                        .with_main_axis_alignment(alignment)
                        .with_cross_axis_alignment(CrossAxisAlignment::Start)
                        .with_spacing(spacing)
                        .with_vertical_direction(if reversed {
                            VerticalDirection::Up
                        } else {
                            VerticalDirection::Down
                        }),
                );
                let run = frame(
                    over(
                        box_node(column),
                        extents.iter().map(|&h| leaf(10.0, h)).collect(),
                    ),
                    BoxConstraints::tight(Size::new(100.0, 200.0)),
                );
                let case = format!("column {alignment:?} spacing {spacing} {reading}");
                let expected: Vec<_> = (0..3)
                    .map(|i| placed(0.0, main(i), 10.0, extents[i]))
                    .collect();
                mismatches.check(&case, "children", placements(&run, 3), expected);
            }
        }
    }
    mismatches.assert_none("flex main-axis alignment");
}

/// Every cross-axis alignment. A child's cross position is
/// `_getChildCrossAxisOffset`: start 0, end `cross − child`, center
/// `(cross − child)/2`, stretch 0 with the child tight to the cross maximum,
/// measured from the cross start edge, which is the top for a row read down
/// and the bottom for one read up, the left for a column read left-to-right
/// and the right for one read right-to-left. Baseline places each child at
/// `max(baseline) − its baseline`.
pub(super) fn harness_flex_cross_axis_alignment_places_children_across() {
    let mut mismatches = Mismatches::default();
    // Row 200×100, children 20×10, 30×20, 30×30 at x = 0, 20, 50.
    let xs = [0.0, 20.0, 50.0];
    let row_sizes = [(20.0, 10.0), (30.0, 20.0), (30.0, 30.0)];
    let row_cases: [(&str, CrossAxisAlignment, VerticalDirection, [f64; 3], bool); 7] = [
        (
            "start, down",
            CrossAxisAlignment::Start,
            VerticalDirection::Down,
            [0.0, 0.0, 0.0],
            false,
        ),
        // 100 − h
        (
            "end, down",
            CrossAxisAlignment::End,
            VerticalDirection::Down,
            [90.0, 80.0, 70.0],
            false,
        ),
        // (100 − h)/2
        (
            "center, down",
            CrossAxisAlignment::Center,
            VerticalDirection::Down,
            [45.0, 40.0, 35.0],
            false,
        ),
        // tight to 100 at 0
        (
            "stretch, down",
            CrossAxisAlignment::Stretch,
            VerticalDirection::Down,
            [0.0, 0.0, 0.0],
            true,
        ),
        // start is the bottom: 100 − h
        (
            "start, up",
            CrossAxisAlignment::Start,
            VerticalDirection::Up,
            [90.0, 80.0, 70.0],
            false,
        ),
        // end is the top
        (
            "end, up",
            CrossAxisAlignment::End,
            VerticalDirection::Up,
            [0.0, 0.0, 0.0],
            false,
        ),
        (
            "center, up",
            CrossAxisAlignment::Center,
            VerticalDirection::Up,
            [45.0, 40.0, 35.0],
            false,
        ),
    ];
    for (name, cross, vertical, ys, stretched) in row_cases {
        let row = Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(cross)
                .with_vertical_direction(vertical),
        );
        let run = frame(
            over(
                box_node(row),
                row_sizes.iter().map(|&(w, h)| leaf(w, h)).collect(),
            ),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
        );
        let expected: Vec<_> = (0..3)
            .map(|i| {
                let (w, h) = row_sizes[i];
                placed(xs[i], ys[i], w, if stretched { 100.0 } else { h })
            })
            .collect();
        mismatches.check(
            &format!("row {name}"),
            "children",
            placements(&run, 3),
            expected,
        );
    }

    // Column 100×200, children 10×20, 20×30, 30×30 at y = 0, 20, 50.
    let ys = [0.0, 20.0, 50.0];
    let column_sizes = [(10.0, 20.0), (20.0, 30.0), (30.0, 30.0)];
    let column_cases: [(&str, CrossAxisAlignment, TextDirection, [f64; 3], bool); 7] = [
        (
            "start, ltr",
            CrossAxisAlignment::Start,
            TextDirection::Ltr,
            [0.0, 0.0, 0.0],
            false,
        ),
        (
            "end, ltr",
            CrossAxisAlignment::End,
            TextDirection::Ltr,
            [90.0, 80.0, 70.0],
            false,
        ),
        (
            "center, ltr",
            CrossAxisAlignment::Center,
            TextDirection::Ltr,
            [45.0, 40.0, 35.0],
            false,
        ),
        (
            "stretch, ltr",
            CrossAxisAlignment::Stretch,
            TextDirection::Ltr,
            [0.0, 0.0, 0.0],
            true,
        ),
        // start is the right edge: 100 − w
        (
            "start, rtl",
            CrossAxisAlignment::Start,
            TextDirection::Rtl,
            [90.0, 80.0, 70.0],
            false,
        ),
        (
            "end, rtl",
            CrossAxisAlignment::End,
            TextDirection::Rtl,
            [0.0, 0.0, 0.0],
            false,
        ),
        (
            "stretch, rtl",
            CrossAxisAlignment::Stretch,
            TextDirection::Rtl,
            [0.0, 0.0, 0.0],
            true,
        ),
    ];
    for (name, cross, direction, xs, stretched) in column_cases {
        let column = Mounted::new(
            RenderFlex::column()
                .with_cross_axis_alignment(cross)
                .with_text_direction(direction),
        );
        let run = frame(
            over(
                box_node(column),
                column_sizes.iter().map(|&(w, h)| leaf(w, h)).collect(),
            ),
            BoxConstraints::tight(Size::new(100.0, 200.0)),
        );
        let expected: Vec<_> = (0..3)
            .map(|i| {
                let (w, h) = column_sizes[i];
                placed(xs[i], ys[i], if stretched { 100.0 } else { w }, h)
            })
            .collect();
        mismatches.check(
            &format!("column {name}"),
            "children",
            placements(&run, 3),
            expected,
        );
    }

    // Baseline: children of heights 30, 40, 20 with alphabetic baselines at
    // 25, 10, 15. The highest baseline is 25, so each child sits at
    // `25 − baseline`: 0, 15, 10. Under loose constraints the cross extent is
    // `max(above) + max(below)` = 25 + max(5, 30, 5) = 55.
    let baselines = [(30.0, 25.0), (40.0, 10.0), (20.0, 15.0)];
    let row = Mounted::new(
        RenderFlex::row()
            .with_main_axis_size(MainAxisSize::Min)
            .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
            .with_text_baseline(TextBaseline::Alphabetic),
    );
    let run = frame(
        over(
            box_node(row),
            baselines
                .iter()
                .map(|&(height, baseline)| {
                    box_node(SizedBaselineProbe {
                        box_size: Size::new(20.0, height),
                        alphabetic_offset: Some(baseline),
                    })
                })
                .collect(),
        ),
        BoxConstraints::loose(Size::new(200.0, 200.0)),
    );
    mismatches.check(
        "row baseline",
        "box size",
        run.box_geometry(run.root()),
        Size::new(60.0, 55.0),
    );
    mismatches.check(
        "row baseline",
        "children",
        placements(&run, 3),
        vec![
            placed(0.0, 0.0, 20.0, 30.0),
            placed(20.0, 15.0, 20.0, 40.0),
            placed(40.0, 10.0, 20.0, 20.0),
        ],
    );
    mismatches.assert_none("flex cross-axis alignment");
}

/// `MainAxisSize`: `max` takes the main maximum when it is bounded and the
/// children's extent when it is not; `min` takes the children's extent
/// (`Σ extents + (n−1)·spacing`), which leaves no free space, so every
/// alignment packs from the start. The cross extent is the largest child's,
/// constrained, or the cross maximum for a stretched flex.
pub(super) fn harness_flex_main_axis_size_decides_the_main_extent() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, RenderFlex, BoxConstraints, Size, [f64; 3]); 6] = [
        (
            "max, bounded",
            RenderFlex::row().with_main_axis_size(MainAxisSize::Max),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(200.0, 30.0),
            [0.0, 20.0, 50.0],
        ),
        (
            "max, unbounded main",
            RenderFlex::row().with_main_axis_size(MainAxisSize::Max),
            BoxConstraints::new(0.0, INF, 0.0, 200.0),
            Size::new(80.0, 30.0),
            [0.0, 20.0, 50.0],
        ),
        (
            // 80 wide: end has no free space to lead with
            "min, end",
            RenderFlex::row()
                .with_main_axis_size(MainAxisSize::Min)
                .with_main_axis_alignment(MainAxisAlignment::End),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(80.0, 30.0),
            [0.0, 20.0, 50.0],
        ),
        (
            // 80 + 2·12 = 104
            "min, spacing 12",
            RenderFlex::row()
                .with_main_axis_size(MainAxisSize::Min)
                .with_spacing(12.0),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(104.0, 30.0),
            [0.0, 32.0, 74.0],
        ),
        (
            // min width 150 wins over 80; the 70 of free space centres
            "min below the minimum, center",
            RenderFlex::row()
                .with_main_axis_size(MainAxisSize::Min)
                .with_main_axis_alignment(MainAxisAlignment::Center),
            BoxConstraints::new(150.0, 200.0, 0.0, 200.0),
            Size::new(150.0, 30.0),
            [35.0, 55.0, 85.0],
        ),
        (
            // stretched children take the cross maximum, 200
            "min, stretch",
            RenderFlex::row()
                .with_main_axis_size(MainAxisSize::Min)
                .with_cross_axis_alignment(CrossAxisAlignment::Stretch),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(80.0, 200.0),
            [0.0, 20.0, 50.0],
        ),
    ];
    for (name, flex, constraints, size, xs) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(flex)),
                vec![leaf(20.0, 10.0), leaf(30.0, 20.0), leaf(30.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        let got: Vec<f64> = placements(&run, 3).iter().map(|(at, _)| at.dx).collect();
        mismatches.check(name, "child x", got, xs.to_vec());
    }
    mismatches.assert_none("flex main-axis size");
}

/// Flex factors: the space left after the inflexible children and the
/// spacing, `free = max − Σ inflexible − (n−1)·spacing`, is split as
/// `free · flex / Σflex`. A tight child takes its share exactly; a loose
/// one takes at most its share, and the space it leaves is free space the
/// main-axis alignment distributes.
pub(super) fn harness_flex_factors_split_the_remaining_space() {
    let mut mismatches = Mismatches::default();
    let tight = |flex| Some(FlexParentData::flexible(flex).with_fit(FlexFit::Tight));
    let loose = |flex| Some(FlexParentData::flexible(flex).with_fit(FlexFit::Loose));
    let cases: [(&str, RenderFlex, Vec<FlexChild>, Vec<(Offset, Size)>); 5] = [
        (
            // free = 200 − 40 = 160 → 40 and 120
            "tight 1 and 3",
            RenderFlex::row(),
            vec![
                (40.0, 10.0, None),
                (5.0, 10.0, tight(1)),
                (5.0, 10.0, tight(3)),
            ],
            vec![
                placed(0.0, 0.0, 40.0, 10.0),
                placed(40.0, 0.0, 40.0, 10.0),
                placed(80.0, 0.0, 120.0, 10.0),
            ],
        ),
        (
            // free = 200 − 40 − 2·10 = 140 → 35 and 105
            "tight 1 and 3, spacing 10",
            RenderFlex::row().with_spacing(10.0),
            vec![
                (40.0, 10.0, None),
                (5.0, 10.0, tight(1)),
                (5.0, 10.0, tight(3)),
            ],
            vec![
                placed(0.0, 0.0, 40.0, 10.0),
                placed(50.0, 0.0, 35.0, 10.0),
                placed(95.0, 0.0, 105.0, 10.0),
            ],
        ),
        (
            // shares 40 and 120; the loose children keep 20 and 30, so
            // 200 − 90 = 110 is left, and end leads with all of it
            "loose 1 and 3, end",
            RenderFlex::row().with_main_axis_alignment(MainAxisAlignment::End),
            vec![
                (40.0, 10.0, None),
                (20.0, 10.0, loose(1)),
                (30.0, 10.0, loose(3)),
            ],
            vec![
                placed(110.0, 0.0, 40.0, 10.0),
                placed(150.0, 0.0, 20.0, 10.0),
                placed(170.0, 0.0, 30.0, 10.0),
            ],
        ),
        (
            // a loose child larger than its share is held to it: shares 80
            // and 80, the first keeps 20 and the second is capped at 80
            "loose capped at its share",
            RenderFlex::row(),
            vec![
                (40.0, 10.0, None),
                (20.0, 10.0, loose(1)),
                (300.0, 10.0, loose(1)),
            ],
            vec![
                placed(0.0, 0.0, 40.0, 10.0),
                placed(40.0, 0.0, 20.0, 10.0),
                placed(60.0, 0.0, 80.0, 10.0),
            ],
        ),
        (
            // a column read up: free = 200 − 40 = 160 → 80 and 80, laid
            // from the bottom: y = 200 − 40, 160 − 80, 80 − 80
            "column tight 1 and 1, up",
            RenderFlex::column().with_vertical_direction(VerticalDirection::Up),
            vec![
                (10.0, 40.0, None),
                (10.0, 5.0, tight(1)),
                (10.0, 5.0, tight(1)),
            ],
            vec![
                placed(0.0, 160.0, 10.0, 40.0),
                placed(0.0, 80.0, 10.0, 80.0),
                placed(0.0, 0.0, 10.0, 80.0),
            ],
        ),
    ];
    for (name, flex, children, expected) in cases {
        let constraints = if flex.is_horizontal() {
            BoxConstraints::tight(Size::new(200.0, 100.0))
        } else {
            BoxConstraints::tight(Size::new(100.0, 200.0))
        };
        let run = frame(
            over(box_node(Mounted::new(flex)), flex_children(&children)),
            constraints,
        );
        mismatches.check(name, "children", placements(&run, 3), expected);
    }
    mismatches.assert_none("flex factors");
}

/// Cross-axis intrinsics of `RenderFlex` measure inflexible children at an
/// unbounded main extent, subtract their main intrinsics plus spacing from a
/// finite `main_extent`, and divide the remaining main extent across flexible
/// children in proportion to their flex factors.
pub(super) fn harness_flex_cross_intrinsics_allocate_remaining_main_extent_by_flex() {
    // Row at width 180, spacing 5 across 3 children (2 * 5 = 10 spacing):
    // - Child 0 (flex 1 of 3 -> allocated width 40): AreaLeaf area 1200 -> height 1200 / 40 = 30.
    // - Child 1 (inflexible): AreaLeaf max_width 50, area 1000 -> intrinsic width 50, height at 50 is 20
    //   (remaining = 180 - 50 - 10 = 120).
    // - Child 2 (flex 2 of 3 -> allocated width 80): AreaLeaf area 1600 -> height 1600 / 80 = 20.
    // Max cross height at 180 = max(30, 20, 20) = 30. At INF each child is as wide as its largest width,
    // where the heights are 12, 20 and 16.
    let row_tree = box_node(Mounted::new(RenderFlex::row().with_spacing(5.0)))
        .child(
            box_node(AreaLeaf {
                min_width: 10.0,
                max_width: 100.0,
                area: 1200.0,
                laid_out_height: 0.0,
            })
            .with_flex_parent_data(FlexParentData::flexible(1)),
        )
        .child(box_node(AreaLeaf {
            min_width: 10.0,
            max_width: 50.0,
            area: 1000.0,
            laid_out_height: 0.0,
        }))
        .child(
            box_node(AreaLeaf {
                min_width: 10.0,
                max_width: 100.0,
                area: 1600.0,
                laid_out_height: 0.0,
            })
            .with_flex_parent_data(FlexParentData::flexible(2)),
        );
    let mut row_run = frame(row_tree, BoxConstraints::tight(Size::new(200.0, 100.0)));
    let row_root = row_run.root();
    assert_eq!(row_run.min_intrinsic_height(row_root, 180.0), 30.0);
    assert_eq!(row_run.max_intrinsic_height(row_root, 180.0), 30.0);
    assert_eq!(row_run.min_intrinsic_height(row_root, INF), 20.0);
    assert_eq!(row_run.max_intrinsic_height(row_root, INF), 20.0);

    // All-inflexible row (`total_flex == 0`): each child is asked for its height at an open width.
    let inflexible_row =
        box_node(Mounted::new(RenderFlex::row().with_spacing(5.0))).child(box_node(AreaLeaf {
            min_width: 10.0,
            max_width: 50.0,
            area: 1000.0,
            laid_out_height: 0.0,
        }));
    let mut inflexible_run = frame(
        inflexible_row,
        BoxConstraints::tight(Size::new(200.0, 100.0)),
    );
    let inflexible_root = inflexible_run.root();
    assert_eq!(
        inflexible_run.min_intrinsic_height(inflexible_root, 180.0),
        20.0
    );
    assert_eq!(
        inflexible_run.min_intrinsic_height(inflexible_root, INF),
        20.0
    );

    // Column at height 180, spacing 5 across 3 children (remaining height = 120):
    // - Child 0 (flex 1 of 3 -> allocated height 40): AreaLeaf area 1400 -> width 1400 / 40 = 35.
    // - Child 1 (inflexible): intrinsic height 50, constant width 20.
    // - Child 2 (flex 2 of 3 -> allocated height 80): AreaLeaf area 1600 -> width 1600 / 80 = 20.
    let col_tree = box_node(Mounted::new(RenderFlex::column().with_spacing(5.0)))
        .child(
            box_node(AreaLeaf {
                min_width: 10.0,
                max_width: 100.0,
                area: 1400.0,
                laid_out_height: 0.0,
            })
            .with_flex_parent_data(FlexParentData::flexible(1)),
        )
        .child(leaf(20.0, 50.0))
        .child(
            box_node(AreaLeaf {
                min_width: 10.0,
                max_width: 100.0,
                area: 1600.0,
                laid_out_height: 0.0,
            })
            .with_flex_parent_data(FlexParentData::flexible(2)),
        );
    let mut col_run = frame(col_tree, BoxConstraints::tight(Size::new(100.0, 200.0)));
    let col_root = col_run.root();
    assert_eq!(col_run.min_intrinsic_width(col_root, 180.0), 35.0);
    assert_eq!(col_run.max_intrinsic_width(col_root, 180.0), 35.0);
    // At unbounded height, AreaLeaf reports its unbounded min/max widths (10 and 100 vs fixed 20).
    assert_eq!(col_run.min_intrinsic_width(col_root, INF), 20.0);
    assert_eq!(col_run.max_intrinsic_width(col_root, INF), 100.0);
}

/// A lone child has no space to share, so `SpaceBetween` puts it where `Start`
/// does: at the edge the row or column begins from, which is the right edge
/// under RTL and the bottom one under `VerticalDirection::Up`. Every alignment
/// mirrors: a flipped child stands where the plain one does, measured from the
/// other edge.
pub(super) fn harness_flex_main_axis_alignment_mirrors_a_lone_child() {
    let mut mismatches = Mismatches::default();
    let free = 200.0 - 30.0;
    for (alignment, from_start) in [
        (MainAxisAlignment::Start, 0.0),
        (MainAxisAlignment::End, free),
        (MainAxisAlignment::Center, free / 2.0),
        (MainAxisAlignment::SpaceBetween, 0.0),
        (MainAxisAlignment::SpaceAround, free / 2.0),
        (MainAxisAlignment::SpaceEvenly, free / 2.0),
    ] {
        for reversed in [false, true] {
            let main = if reversed {
                free - from_start
            } else {
                from_start
            };
            let row = Mounted::new(
                RenderFlex::row()
                    .with_main_axis_alignment(alignment)
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_text_direction(if reversed {
                        TextDirection::Rtl
                    } else {
                        TextDirection::Ltr
                    }),
            );
            let run = frame(
                over(box_node(row), vec![leaf(30.0, 10.0)]),
                BoxConstraints::tight(Size::new(200.0, 100.0)),
            );
            mismatches.check(
                &format!("row {alignment:?} rtl {reversed}"),
                "child",
                placements(&run, 1),
                vec![placed(main, 0.0, 30.0, 10.0)],
            );

            let column = Mounted::new(
                RenderFlex::column()
                    .with_main_axis_alignment(alignment)
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_vertical_direction(if reversed {
                        VerticalDirection::Up
                    } else {
                        VerticalDirection::Down
                    }),
            );
            let run = frame(
                over(box_node(column), vec![leaf(10.0, 30.0)]),
                BoxConstraints::tight(Size::new(100.0, 200.0)),
            );
            mismatches.check(
                &format!("column {alignment:?} up {reversed}"),
                "child",
                placements(&run, 1),
                vec![placed(0.0, main, 10.0, 30.0)],
            );
        }
    }
    mismatches.assert_none("flex with one child");
}

/// A wrap asked how tall it is at a width measures each child at the width the
/// layout gives it, which is never more than the wrap's own: a child of area
/// 6000 that would like 300 is 60 tall in a wrap of 100, not the 20 of its
/// unwrapped width. A vertical wrap answers its width the same way. A wrap without
/// children takes nothing.
pub(super) fn harness_wrap_intrinsic_cross_extent_bounds_a_child_by_the_wrap() {
    let wide = || {
        box_node(AreaLeaf {
            min_width: 10.0,
            max_width: 300.0,
            area: 6000.0,
            laid_out_height: 0.0,
        })
    };
    let mut run = frame(
        box_node(Mounted::new(RenderIntrinsicHeight::new())).child(
            box_node(Mounted::new(RenderWrap::new()))
                .label("wrap")
                .child(wide()),
        ),
        BoxConstraints::new(0.0, 100.0, 0.0, 1000.0),
    );
    let wrap = run.id("wrap");
    assert_eq!(run.box_geometry(wrap), Size::new(100.0, 60.0));
    assert_eq!(run.min_intrinsic_height(wrap, 100.0), 60.0);
    assert_eq!(run.max_intrinsic_height(wrap, 100.0), 60.0);
    assert_eq!(run.max_intrinsic_height(wrap, INF), 20.0);

    let mut run = frame(
        box_node(Mounted::new(RenderIntrinsicWidth::new(None, None))).child(
            box_node(Mounted::new(
                RenderWrap::new().with_direction(Axis::Vertical),
            ))
            .label("wrap")
            .child(box_node(Mounted::new(RenderRotatedBox::new(1))).child(wide())),
        ),
        BoxConstraints::new(0.0, 1000.0, 0.0, 100.0),
    );
    let wrap = run.id("wrap");
    assert_eq!(run.box_geometry(wrap), Size::new(60.0, 100.0));
    assert_eq!(run.min_intrinsic_width(wrap, 100.0), 60.0);
    assert_eq!(run.max_intrinsic_width(wrap, 100.0), 60.0);

    for direction in [Axis::Horizontal, Axis::Vertical] {
        let mut run = frame(
            box_node(Mounted::new(RenderWrap::new().with_direction(direction))).label("wrap"),
            BoxConstraints::UNCONSTRAINED,
        );
        let wrap = run.id("wrap");
        let across = match direction {
            Axis::Horizontal => run.max_intrinsic_height(wrap, 100.0),
            Axis::Vertical => run.max_intrinsic_width(wrap, 100.0),
        };
        assert_eq!(across, 0.0, "a wrap without children, {direction:?}");
    }
}

/// Non-positive `FlexParentData::flex` values (`None`, `Some(0)`, or `Some(-k)`)
/// are treated as inflexible in Pass 1 and contribute zero to `total_flex`, and
/// `i32::MAX` flex factors sum in `i64` without overflow across layout and
/// intrinsics.
pub(super) fn harness_flex_non_positive_flex_factor_lays_out_as_inflexible() {
    for non_positive in [
        FlexParentData::default(),
        FlexParentData::flexible(0),
        FlexParentData::flexible(-2),
    ] {
        let tight_one = FlexParentData::flexible(1).with_fit(FlexFit::Tight);
        let mut run = frame(
            box_node(Mounted::new(RenderFlex::row()))
                .child(
                    leaf(40.0, 15.0)
                        .label("c0")
                        .with_flex_parent_data(non_positive),
                )
                .child(
                    leaf(10.0, 20.0)
                        .label("c1")
                        .with_flex_parent_data(tight_one),
                ),
            BoxConstraints::tight(Size::new(200.0, 50.0)),
        );
        assert_eq!(
            placements(&run, 2),
            vec![placed(0.0, 0.0, 40.0, 15.0), placed(40.0, 0.0, 160.0, 20.0),]
        );
        let root = run.root();
        assert_eq!(run.min_intrinsic_width(root, 50.0), 50.0);
        assert_eq!(run.max_intrinsic_width(root, 50.0), 50.0);
        assert_eq!(run.min_intrinsic_height(root, 200.0), 20.0);
        assert_eq!(run.max_intrinsic_height(root, 200.0), 20.0);
    }

    // Two `i32::MAX` tight children split a 200px row 50/50 without `i32` sum overflow.
    let mut max_flex_run =
        frame(
            box_node(Mounted::new(RenderFlex::row()))
                .child(leaf(10.0, 20.0).label("c0").with_flex_parent_data(
                    FlexParentData::flexible(i32::MAX).with_fit(FlexFit::Tight),
                ))
                .child(leaf(30.0, 25.0).label("c1").with_flex_parent_data(
                    FlexParentData::flexible(i32::MAX).with_fit(FlexFit::Tight),
                )),
            BoxConstraints::tight(Size::new(200.0, 50.0)),
        );
    assert_eq!(
        placements(&max_flex_run, 2),
        vec![
            placed(0.0, 0.0, 100.0, 20.0),
            placed(100.0, 0.0, 100.0, 25.0),
        ]
    );
    let max_root = max_flex_run.root();
    assert_eq!(max_flex_run.max_intrinsic_width(max_root, 50.0), 60.0);
    assert_eq!(max_flex_run.max_intrinsic_height(max_root, 200.0), 25.0);
}

#[derive(Debug)]
struct ZeroAllocDryReference {
    baseline_aligned: bool,
}

impl Inspect for ZeroAllocDryReference {
    fn kind(&self) -> &'static str {
        "ZeroAllocDryReference"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for ZeroAllocDryReference {
    type Arity = flui_foundation::Variable;
    type ParentData = FlexParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Variable, FlexParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let c = *ctx.constraints();
        for i in 0..ctx.child_count() {
            let _ = ctx.layout_child(i, c.loosen())?;
            ctx.position_child(i, Offset::ZERO);
        }
        Ok(c.biggest())
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Queries each child under the same distinct/shared constraint shapes as the N-child row
        // without allocating any container scratch buffer, isolating flui-rendering's query-driver
        // allocations.
        let child_count = ctx.child_count();
        let inflexible_count = child_count.div_ceil(2) as f64;
        let total_flex: f64 = (0..child_count)
            .filter(|index| index % 2 == 1)
            .map(|index| ((index % 3) + 1) as f64)
            .sum();
        let loose = BoxConstraints::new(0.0, INF, 0.0, constraints.max_height);
        let remaining = (constraints.max_width
            - inflexible_count * 20.0
            - child_count.saturating_sub(1) as f64 * 4.0)
            .max(0.0);
        for index in 0..child_count {
            let c = if index % 2 == 0 {
                loose
            } else {
                let flex = ((index % 3) + 1) as f64;
                let share = remaining * (flex / total_flex);
                if index % 4 == 1 {
                    BoxConstraints::new(share, share, 0.0, constraints.max_height)
                } else {
                    BoxConstraints::new(0.0, share, 0.0, constraints.max_height)
                }
            };
            let _ = ctx.child_dry_layout(index, c)?;
            if self.baseline_aligned {
                let _ = ctx.child_dry_baseline(index, c, TextBaseline::Alphabetic)?;
            }
        }
        Ok(constraints.biggest())
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let child_count = ctx.child_count();
        let inflexible_count = child_count.div_ceil(2) as f64;
        let total_flex: f64 = (0..child_count)
            .filter(|index| index % 2 == 1)
            .map(|index| ((index % 3) + 1) as f64)
            .sum();
        let loose = BoxConstraints::new(0.0, INF, 0.0, constraints.max_height);
        let remaining = (constraints.max_width
            - inflexible_count * 20.0
            - child_count.saturating_sub(1) as f64 * 4.0)
            .max(0.0);
        for index in 0..child_count {
            let c = if index % 2 == 0 {
                loose
            } else {
                let flex = ((index % 3) + 1) as f64;
                let share = remaining * (flex / total_flex);
                if index % 4 == 1 {
                    BoxConstraints::new(share, share, 0.0, constraints.max_height)
                } else {
                    BoxConstraints::new(0.0, share, 0.0, constraints.max_height)
                }
            };
            let _ = ctx.child_dry_layout(index, c)?;
            let _ = ctx.child_dry_baseline(index, c, baseline)?;
        }
        Ok(Some(0.0))
    }
}

/// Laying out an 8-child `RenderFlex` (both standard and baseline-aligned)
/// allocates zero heap blocks, dry-layout and dry-baseline add zero container
/// allocations beyond `flui-rendering`'s query walk, and a 12-child row spills
/// only the scratch buffers its alignment and query path require while keeping
/// dry queries equal to live geometry and baselines.
pub(super) fn harness_flex_perform_layout_allocates_nothing_up_to_eight_children() {
    use flui_foundation::testing::heap::CountingAllocator;

    assert!(
        CountingAllocator::is_installed(),
        "render_object_harness must install CountingAllocator"
    );

    for (child_count, expected_live_allocs, expected_dry_layout_allocs, expected_dry_base_allocs) in [
        (8_i32, (0_u64, 0_u64), (0_u64, 0_u64), (0_u64, 0_u64)),
        (12_i32, (1_u64, 1_u64), (1_u64, 1_u64), (2_u64, 2_u64)),
    ] {
        for alignment in [CrossAxisAlignment::Center, CrossAxisAlignment::Baseline] {
            let is_baseline = alignment == CrossAxisAlignment::Baseline;
            let meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
            let last_layout = std::rc::Rc::clone(&meter.layout);
            let last_dry_layout = std::rc::Rc::clone(&meter.dry_layout);
            let last_dry_baseline = std::rc::Rc::clone(&meter.dry_baseline);
            let add_children = |mut parent: TreeNode| {
                for index in 0..child_count {
                    let child = box_node(AreaLeaf {
                        min_width: 10.0,
                        max_width: 20.0,
                        area: 240.0 + f64::from(index) * 20.0,
                        laid_out_height: 0.0,
                    });
                    let child = if index % 2 == 0 {
                        child
                    } else {
                        let fit = if index % 4 == 1 {
                            FlexFit::Tight
                        } else {
                            FlexFit::Loose
                        };
                        child.with_flex_parent_data(
                            FlexParentData::flexible((index % 3) + 1).with_fit(fit),
                        )
                    };
                    parent = parent.child(child);
                }
                parent
            };
            let build_flex = || {
                add_children(
                    box_node(Mounted::new(
                        RenderFlex::row()
                            .with_main_axis_size(MainAxisSize::Min)
                            .with_cross_axis_alignment(alignment)
                            .with_spacing(4.0),
                    ))
                    .label("flex"),
                )
            };

            let mut run = RenderTester::mount(box_node(meter).child(build_flex()))
                .with_constraints(BoxConstraints::loose(Size::new(400.0, 80.0)))
                .run_frame();

            let target_constraints = BoxConstraints::loose(Size::new(480.0, 96.0));
            run.owner_mut()
                .set_root_constraints(Some(target_constraints));
            run.pump_frames(1);
            let live_delta = last_layout.get();
            let want_live = if is_baseline {
                expected_live_allocs.1
            } else {
                expected_live_allocs.0
            };
            assert_eq!(
                live_delta.allocations, want_live,
                "children={child_count}, alignment={alignment:?}: RenderFlex::perform_layout allocated {live_delta:?}"
            );
            if child_count <= 8 {
                assert_eq!(live_delta.allocated_bytes, 0);
            }

            let flex_id = run.id("flex");
            let live_size = run.box_geometry(flex_id);

            let ref_meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
            let ref_dry_layout = std::rc::Rc::clone(&ref_meter.dry_layout);
            let ref_dry_baseline = std::rc::Rc::clone(&ref_meter.dry_baseline);
            let mut ref_run = RenderTester::mount(box_node(ref_meter).child(add_children(
                box_node(ZeroAllocDryReference {
                    baseline_aligned: is_baseline,
                }),
            )))
            .with_constraints(BoxConstraints::loose(Size::new(400.0, 80.0)))
            .run_frame();

            let root = run.root();
            let ref_root = ref_run.root();
            for warm in [
                Size::new(400.0, 80.0),
                Size::new(420.0, 84.0),
                Size::new(440.0, 88.0),
                Size::new(460.0, 92.0),
            ] {
                let _ = run.dry_layout(root, BoxConstraints::loose(warm));
                let _ =
                    run.dry_baseline(root, BoxConstraints::loose(warm), TextBaseline::Alphabetic);
                let _ = ref_run.dry_layout(ref_root, BoxConstraints::loose(warm));
                let _ = ref_run.dry_baseline(
                    ref_root,
                    BoxConstraints::loose(warm),
                    TextBaseline::Alphabetic,
                );
            }

            let dry_query_constraints = BoxConstraints::loose(Size::new(500.0, 100.0));
            let dry_size_at_target = run.dry_layout(flex_id, target_constraints);
            assert_eq!(
                dry_size_at_target, live_size,
                "children={child_count}, alignment={alignment:?}: dry_layout must match live size"
            );

            let _ = run.dry_layout(root, dry_query_constraints);
            let _ = ref_run.dry_layout(ref_root, dry_query_constraints);
            let want_dry_layout = if is_baseline {
                expected_dry_layout_allocs.1
            } else {
                expected_dry_layout_allocs.0
            };
            assert_eq!(
                last_dry_layout.get().allocations,
                ref_dry_layout.get().allocations + want_dry_layout,
                "children={child_count}, alignment={alignment:?}: unexpected dry_layout allocations ({:?} vs ref {:?})",
                last_dry_layout.get(),
                ref_dry_layout.get()
            );
            if child_count <= 8 {
                assert_eq!(
                    last_dry_layout.get().allocated_bytes,
                    ref_dry_layout.get().allocated_bytes
                );
            }

            let dry_base_constraints = BoxConstraints::loose(Size::new(520.0, 104.0));
            let _ = run.dry_baseline(root, dry_base_constraints, TextBaseline::Alphabetic);
            let _ = ref_run.dry_baseline(ref_root, dry_base_constraints, TextBaseline::Alphabetic);
            let want_dry_base = if is_baseline {
                expected_dry_base_allocs.1
            } else {
                expected_dry_base_allocs.0
            };
            assert_eq!(
                last_dry_baseline.get().allocations,
                ref_dry_baseline.get().allocations + want_dry_base,
                "children={child_count}, alignment={alignment:?}: unexpected dry_baseline allocations ({:?} vs ref {:?})",
                last_dry_baseline.get(),
                ref_dry_baseline.get()
            );
            if child_count <= 8 {
                assert_eq!(
                    last_dry_baseline.get().allocated_bytes,
                    ref_dry_baseline.get().allocated_bytes
                );
            }

            // Verify dry_baseline matches live baseline at target_constraints for both baseline kinds.
            let live_alpha = run.baseline(flex_id, TextBaseline::Alphabetic);
            let live_ideo = run.baseline(flex_id, TextBaseline::Ideographic);
            let dry_alpha = run.dry_baseline(flex_id, target_constraints, TextBaseline::Alphabetic);
            let dry_ideo = run.dry_baseline(flex_id, target_constraints, TextBaseline::Ideographic);
            assert!(
                live_alpha.is_some(),
                "AreaLeaf children report an alphabetic baseline"
            );
            assert_eq!(dry_alpha, live_alpha);
            assert_eq!(dry_ideo, live_ideo);
            assert_eq!(dry_ideo, None);
            if is_baseline {
                // Under Baseline alignment on Alphabetic, every child shifts so its baseline lands at max_height == live_size.height.
                assert_eq!(dry_alpha, Some(live_size.height));
            }
        }
    }
}

// ============================================================================
// RenderStack / RenderIndexedStack
// ============================================================================

/// `RenderStack.layoutNonPositionedChild` places a child at
/// `alignment.alongOffset(size − child)`.
pub(super) fn harness_stack_aligns_its_non_positioned_children() {
    let mut mismatches = Mismatches::default();
    for (name, alignment) in NINE_ALIGNMENTS {
        let stack = over(
            box_node(Mounted::new(RenderStack::new().with_alignment(alignment))),
            vec![leaf(40.0, 20.0)],
        );
        let run = frame(stack, BoxConstraints::tight(Size::new(100.0, 100.0)));
        let expected = along(alignment, Size::new(60.0, 80.0));
        mismatches.check(
            name,
            "stack child",
            placements(&run, 1)[0],
            (expected, Size::new(40.0, 20.0)),
        );

        let indexed = over(
            box_node(Mounted::new(RenderIndexedStack::of(
                RenderStack::new().with_alignment(alignment),
            ))),
            vec![leaf(40.0, 20.0)],
        );
        let run = frame(indexed, BoxConstraints::tight(Size::new(100.0, 100.0)));
        mismatches.check(
            name,
            "indexed stack child",
            placements(&run, 1)[0],
            (expected, Size::new(40.0, 20.0)),
        );
    }
    mismatches.assert_none("stack alignment");
}

/// `StackFit` under constraints `[50, 200] × [40, 150]`, which are neither
/// tight nor loose, over one 30×30 child: loose lays it out under
/// `constraints.loosen()` (30×30) and the stack takes
/// `max(min, child)` = 50×40; expand under `tight(biggest)` (200×150, and so
/// the stack); passthrough under the constraints as they are, so the child
/// is held to the minimum 50×40, which differs from loose.
pub(super) fn harness_stack_fit_decides_its_non_positioned_constraints() {
    let mut mismatches = Mismatches::default();
    let constraints = BoxConstraints::new(50.0, 200.0, 40.0, 150.0);
    let cases = [
        (
            "loose",
            StackFit::Loose,
            Size::new(50.0, 40.0),
            Size::new(30.0, 30.0),
        ),
        (
            "expand",
            StackFit::Expand,
            Size::new(200.0, 150.0),
            Size::new(200.0, 150.0),
        ),
        (
            "passthrough",
            StackFit::Passthrough,
            Size::new(50.0, 40.0),
            Size::new(50.0, 40.0),
        ),
    ];
    for (name, fit, size, child) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderStack::new().with_fit(fit))),
                vec![leaf(30.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(name, "stack size", run.box_geometry(run.root()), size);
        mismatches.check(
            name,
            "stack child",
            placements(&run, 1)[0],
            (Offset::ZERO, child),
        );

        let run = frame(
            over(
                box_node(Mounted::new(RenderIndexedStack::of(
                    RenderStack::new().with_fit(fit),
                ))),
                vec![leaf(30.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(
            name,
            "indexed stack size",
            run.box_geometry(run.root()),
            size,
        );
        mismatches.check(
            name,
            "indexed stack child",
            placements(&run, 1)[0],
            (Offset::ZERO, child),
        );
    }
    mismatches.assert_none("stack fit");
}

/// `RenderStack.layoutPositionedChild` in a 200×100 stack over a 40×20
/// child: left and right together make the width tight to
/// `200 − left − right`, otherwise `width` does; likewise top, bottom and
/// height. `x = left`, else `200 − right − child`, else the alignment's x;
/// likewise y.
pub(super) fn harness_stack_positioned_insets_place_and_size_children() {
    let mut mismatches = Mismatches::default();
    let p = StackParentData::new;
    let cases: [(&str, StackParentData, Alignment, (Offset, Size)); 12] = [
        (
            "left",
            p().with_left(10.0),
            Alignment::TOP_LEFT,
            placed(10.0, 0.0, 40.0, 20.0),
        ),
        (
            "top",
            p().with_top(10.0),
            Alignment::TOP_LEFT,
            placed(0.0, 10.0, 40.0, 20.0),
        ),
        // 200 − 10 − 40
        (
            "right",
            p().with_right(10.0),
            Alignment::TOP_LEFT,
            placed(150.0, 0.0, 40.0, 20.0),
        ),
        // 100 − 10 − 20
        (
            "bottom",
            p().with_bottom(10.0),
            Alignment::TOP_LEFT,
            placed(0.0, 70.0, 40.0, 20.0),
        ),
        // width 200 − 10 − 30 = 160
        (
            "left and right",
            p().with_left(10.0).with_right(30.0),
            Alignment::TOP_LEFT,
            placed(10.0, 0.0, 160.0, 20.0),
        ),
        // height 100 − 10 − 30 = 60
        (
            "top and bottom",
            p().with_top(10.0).with_bottom(30.0),
            Alignment::TOP_LEFT,
            placed(0.0, 10.0, 40.0, 60.0),
        ),
        // the unpositioned axes follow the alignment: ((200−50)/2, (100−20)/2)
        (
            "width, centered",
            p().with_width(50.0),
            Alignment::CENTER,
            placed(75.0, 40.0, 50.0, 20.0),
        ),
        // ((200−40)/2, (100−50)/2)
        (
            "height, centered",
            p().with_height(50.0),
            Alignment::CENTER,
            placed(80.0, 25.0, 40.0, 50.0),
        ),
        (
            "left and width",
            p().with_left(10.0).with_width(50.0),
            Alignment::TOP_LEFT,
            placed(10.0, 0.0, 50.0, 20.0),
        ),
        // 200 − 10 − 50
        (
            "right and width",
            p().with_right(10.0).with_width(50.0),
            Alignment::TOP_LEFT,
            placed(140.0, 0.0, 50.0, 20.0),
        ),
        // the y follows bottom-right: 100 − 20
        (
            "right, bottom-right aligned",
            p().with_right(10.0),
            Alignment::BOTTOM_RIGHT,
            placed(150.0, 80.0, 40.0, 20.0),
        ),
        (
            "fill",
            p().with_left(0.0)
                .with_top(0.0)
                .with_right(0.0)
                .with_bottom(0.0),
            Alignment::TOP_LEFT,
            placed(0.0, 0.0, 200.0, 100.0),
        ),
    ];
    for (name, data, alignment, expected) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderStack::new().with_alignment(alignment))),
                vec![leaf(40.0, 20.0).with_stack_parent_data(data)],
            ),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
        );
        mismatches.check(name, "child", placements(&run, 1)[0], expected);
    }
    mismatches.assert_none("stack positioned");
}

// ============================================================================
// RenderWrap
// ============================================================================

/// Five children in a 200×200 horizontal wrap, main × cross: 60×20, 60×30,
/// 50×10 fill the first run (170, a fourth would make 210 > 200), and
/// 40×20, 40×10 the second (80). The runs are 30 and 20 deep.
const WRAP_CHILDREN: [(f64, f64); 5] = [
    (60.0, 20.0),
    (60.0, 30.0),
    (50.0, 10.0),
    (40.0, 20.0),
    (40.0, 10.0),
];

const WRAP_ALIGNMENTS: [WrapAlignment; 6] = [
    WrapAlignment::Start,
    WrapAlignment::End,
    WrapAlignment::Center,
    WrapAlignment::SpaceBetween,
    WrapAlignment::SpaceAround,
    WrapAlignment::SpaceEvenly,
];

/// A horizontal wrap over [`WRAP_CHILDREN`], or a vertical one over the same
/// children with their axes swapped, in a tight 200×200 box.
fn wrap_run(wrap: RenderWrap, vertical: bool) -> FrameRun {
    let children = WRAP_CHILDREN
        .iter()
        .map(|&(main, cross)| {
            if vertical {
                leaf(cross, main)
            } else {
                leaf(main, cross)
            }
        })
        .collect();
    let wrap = if vertical {
        wrap.with_direction(Axis::Vertical)
    } else {
        wrap.with_direction(Axis::Horizontal)
    };
    frame(
        over(box_node(Mounted::new(wrap)), children),
        BoxConstraints::tight(Size::new(200.0, 200.0)),
    )
}

/// The children's (main, cross) offsets of a wrap, read off its axes.
fn wrap_offsets(run: &FrameRun, vertical: bool) -> Vec<(f64, f64)> {
    placements(run, 5)
        .into_iter()
        .map(|(at, _)| {
            if vertical {
                (at.dy, at.dx)
            } else {
                (at.dx, at.dy)
            }
        })
        .collect()
}

/// `alignment` within each run: `RenderWrap.performLayout` distributes a
/// run's free space `200 − run extent` (30 for the first run's three
/// children, 120 for the second's two) as `_distributeSpace` does: start
/// (0, 0), end (free, 0), center (free/2, 0), spaceBetween (0, free/(n−1)),
/// spaceAround (free/2n, free/n), spaceEvenly (free/(n+1), free/(n+1)).
/// Both directions place the same main offsets; the second run starts 30
/// down (or across).
pub(super) fn harness_wrap_alignment_distributes_each_run() {
    let mut mismatches = Mismatches::default();
    for alignment in WRAP_ALIGNMENTS {
        let first: [f64; 3] = match alignment {
            WrapAlignment::Start => [0.0, 60.0, 120.0],
            WrapAlignment::End => [30.0, 90.0, 150.0],
            WrapAlignment::Center => [15.0, 75.0, 135.0],
            // between 30/2 = 15
            WrapAlignment::SpaceBetween => [0.0, 75.0, 150.0],
            // leading 30/6 = 5, between 10
            WrapAlignment::SpaceAround => [5.0, 75.0, 145.0],
            // 30/4 = 7.5
            WrapAlignment::SpaceEvenly => [7.5, 75.0, 142.5],
            _ => unreachable!("the table names only the six alignments"),
        };
        let second: [f64; 2] = match alignment {
            WrapAlignment::Start => [0.0, 40.0],
            WrapAlignment::End => [120.0, 160.0],
            WrapAlignment::Center => [60.0, 100.0],
            // between 120
            WrapAlignment::SpaceBetween => [0.0, 160.0],
            // leading 120/4 = 30, between 60
            WrapAlignment::SpaceAround => [30.0, 130.0],
            // 120/3 = 40
            WrapAlignment::SpaceEvenly => [40.0, 120.0],
            _ => unreachable!("the table names only the six alignments"),
        };
        let expected = vec![
            (first[0], 0.0),
            (first[1], 0.0),
            (first[2], 0.0),
            (second[0], 30.0),
            (second[1], 30.0),
        ];
        for vertical in [false, true] {
            let run = wrap_run(RenderWrap::new().with_alignment(alignment), vertical);
            let case = format!("{alignment:?}, vertical {vertical}");
            mismatches.check(
                &case,
                "(main, cross)",
                wrap_offsets(&run, vertical),
                expected.clone(),
            );
        }
    }
    mismatches.assert_none("wrap alignment");
}

/// `run_alignment` distributes the cross free space,
/// `200 − Σ run depths − (runs−1)·run_spacing`, over the two runs as
/// `_distributeSpace` does, then adds `run_spacing` between them. Without
/// run spacing the free space is 200 − 50 = 150; with 30 it is 120.
pub(super) fn harness_wrap_run_alignment_distributes_the_runs() {
    let mut mismatches = Mismatches::default();
    for alignment in WRAP_ALIGNMENTS {
        for run_spacing in [0.0, 30.0] {
            let free = 150.0 - run_spacing;
            let (leading, between) = match alignment {
                WrapAlignment::Start => (0.0, 0.0),
                WrapAlignment::End => (free, 0.0),
                WrapAlignment::Center => (free / 2.0, 0.0),
                WrapAlignment::SpaceBetween => (0.0, free),
                WrapAlignment::SpaceAround => (free / 4.0, free / 2.0),
                WrapAlignment::SpaceEvenly => (free / 3.0, free / 3.0),
                _ => unreachable!("the table names only the six alignments"),
            };
            // the second run starts after the first's depth, 30
            let second = leading + 30.0 + between + run_spacing;
            let expected = vec![
                (0.0, leading),
                (60.0, leading),
                (120.0, leading),
                (0.0, second),
                (40.0, second),
            ];
            for vertical in [false, true] {
                let run = wrap_run(
                    RenderWrap::new()
                        .with_run_alignment(alignment)
                        .with_run_spacing(run_spacing),
                    vertical,
                );
                let case = format!("{alignment:?}, run spacing {run_spacing}, vertical {vertical}");
                mismatches.check(
                    &case,
                    "(main, cross)",
                    wrap_offsets(&run, vertical),
                    expected.clone(),
                );
            }
        }
    }
    mismatches.assert_none("wrap run alignment");
}

/// `cross_axis_alignment` places a child in its run's depth as
/// `_getChildCrossAxisOffset` does: start 0, end `depth − child`, center
/// `(depth − child)/2`. The first run is 30 deep (children 20, 30, 10), the
/// second 20 deep at 30 (children 20, 10).
pub(super) fn harness_wrap_cross_alignment_places_children_in_their_run() {
    let mut mismatches = Mismatches::default();
    let cases = [
        (WrapCrossAlignment::Start, [0.0, 0.0, 0.0, 30.0, 30.0]),
        (WrapCrossAlignment::End, [10.0, 0.0, 20.0, 30.0, 40.0]),
        (WrapCrossAlignment::Center, [5.0, 0.0, 10.0, 30.0, 35.0]),
    ];
    for (cross, crosses) in cases {
        let mains = [0.0, 60.0, 120.0, 0.0, 40.0];
        let expected: Vec<_> = mains.into_iter().zip(crosses).collect();
        for vertical in [false, true] {
            let run = wrap_run(RenderWrap::new().with_cross_axis_alignment(cross), vertical);
            let case = format!("{cross:?}, vertical {vertical}");
            mismatches.check(
                &case,
                "(main, cross)",
                wrap_offsets(&run, vertical),
                expected.clone(),
            );
        }
    }
    mismatches.assert_none("wrap cross alignment");
}

/// Spacing and reading direction. `spacing` is added between the children
/// of a run and counts toward the break (a child fits while
/// `extent + spacing + child ≤ 200`). A horizontal wrap flips its main axis
/// for right-to-left text (`x = 200 − x_ltr − child`) and its cross axis for
/// `VerticalDirection::Up`: runs stack from the bottom, the first run at
/// `200 − 30`, the second at `170 − 20`, and start aligns a child to the
/// run's far edge, `run + depth − child`. A vertical wrap flips its main
/// axis for `Up` and its cross axis for right-to-left text.
pub(super) fn harness_wrap_spacing_and_directions_place_children() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, RenderWrap, bool, [(f64, f64); 5]); 6] = [
        (
            // first run 60 + 10 + 60 + 10 + 50 = 190, second 40 + 10 + 40
            "spacing 10",
            RenderWrap::new().with_spacing(10.0),
            false,
            [
                (0.0, 0.0),
                (70.0, 0.0),
                (140.0, 0.0),
                (0.0, 30.0),
                (50.0, 30.0),
            ],
        ),
        (
            // end: free 200 − 190 = 10 and 200 − 90 = 110
            "spacing 10, end",
            RenderWrap::new()
                .with_spacing(10.0)
                .with_alignment(WrapAlignment::End),
            true,
            [
                (10.0, 0.0),
                (80.0, 0.0),
                (150.0, 0.0),
                (110.0, 30.0),
                (160.0, 30.0),
            ],
        ),
        (
            // 200 − (0, 60, 120) − (60, 60, 50); 200 − (0, 40) − 40
            "horizontal, rtl",
            RenderWrap::new().with_text_direction(TextDirection::Rtl),
            false,
            [
                (140.0, 0.0),
                (80.0, 0.0),
                (30.0, 0.0),
                (160.0, 30.0),
                (120.0, 30.0),
            ],
        ),
        (
            // runs at 170 and 150; children at run + depth − child
            "horizontal, up",
            RenderWrap::new().with_vertical_direction(VerticalDirection::Up),
            false,
            [
                (0.0, 180.0),
                (60.0, 170.0),
                (120.0, 190.0),
                (0.0, 150.0),
                (40.0, 160.0),
            ],
        ),
        (
            // main read up: 200 − y_down − child
            "vertical, up",
            RenderWrap::new().with_vertical_direction(VerticalDirection::Up),
            true,
            [
                (140.0, 0.0),
                (80.0, 0.0),
                (30.0, 0.0),
                (160.0, 30.0),
                (120.0, 30.0),
            ],
        ),
        (
            // cross read right-to-left, as "horizontal, up" on the x axis
            "vertical, rtl",
            RenderWrap::new().with_text_direction(TextDirection::Rtl),
            true,
            [
                (0.0, 180.0),
                (60.0, 170.0),
                (120.0, 190.0),
                (0.0, 150.0),
                (40.0, 160.0),
            ],
        ),
    ];
    for (name, wrap, vertical, expected) in cases {
        let run = wrap_run(wrap, vertical);
        mismatches.check(
            name,
            "(main, cross)",
            wrap_offsets(&run, vertical),
            expected.to_vec(),
        );
    }
    mismatches.assert_none("wrap spacing and directions");
}

// ============================================================================
// RenderFittedBox
// ============================================================================

const FITS: [BoxFit; 7] = [
    BoxFit::Fill,
    BoxFit::Contain,
    BoxFit::Cover,
    BoxFit::FitWidth,
    BoxFit::FitHeight,
    BoxFit::None,
    BoxFit::ScaleDown,
];

/// Every `BoxFit` in a tight 200×100 box (aspect 2) over a child smaller
/// (40×40, aspect 1) and one larger (400×100, aspect 4). `applyBoxFit`
/// picks a source rectangle of the child and a destination rectangle of the
/// box, both placed by the alignment (centre here), and the child is painted
/// scaled `destination/source` so the source lands on the destination. The
/// expectation is where the child's two corners land.
pub(super) fn harness_fitted_box_maps_its_child_for_each_fit() {
    let mut mismatches = Mismatches::default();
    for fit in FITS {
        let small: [(f64, f64); 2] = match fit {
            // source 40×40 → destination 200×100
            BoxFit::Fill => [(0.0, 0.0), (200.0, 100.0)],
            // output wider than input: destination (40·100/40, 100), x 50
            BoxFit::Contain | BoxFit::FitHeight => [(50.0, 0.0), (150.0, 100.0)],
            // output wider: source (40, 40·100/200) = 40×20 at y 10,
            // scaled ×5 onto 200×100: y = (0 − 10)·5 = −50
            BoxFit::Cover | BoxFit::FitWidth => [(0.0, -50.0), (200.0, 150.0)],
            // source = destination = min(child, box) = 40×40, centred at
            // ((200−40)/2, (100−40)/2); scale-down leaves a child that fits
            BoxFit::None | BoxFit::ScaleDown => [(80.0, 30.0), (120.0, 70.0)],
        };
        let large: [(f64, f64); 2] = match fit {
            BoxFit::Fill => [(0.0, 0.0), (200.0, 100.0)],
            // output narrower: destination (200, 100·200/400) = 200×50, y 25;
            // scale-down shrinks 400 wide to 200 and keeps the aspect
            BoxFit::Contain | BoxFit::FitWidth | BoxFit::ScaleDown => [(0.0, 25.0), (200.0, 75.0)],
            // output narrower: source (100·200/100, 100) = 200×100 at x 100,
            // unscaled onto the box: x = 0 − 100; none takes the same
            // source = destination = min(child, box) = 200×100, the middle
            BoxFit::Cover | BoxFit::FitHeight | BoxFit::None => [(-100.0, 0.0), (300.0, 100.0)],
        };
        for (child, (width, height), expected) in [
            ("small", (40.0, 40.0), small),
            ("large", (400.0, 100.0), large),
        ] {
            let run = frame(
                over(
                    box_node(Mounted::new(RenderFittedBox::new(
                        fit,
                        Alignment::CENTER,
                        Clip::None,
                    ))),
                    vec![leaf(width, height)],
                ),
                BoxConstraints::tight(Size::new(200.0, 100.0)),
            );
            let case = format!("{fit:?}, {child} child");
            mismatches.check(
                &case,
                "box size",
                run.box_geometry(run.root()),
                Size::new(200.0, 100.0),
            );
            let [top_left, bottom_right] = mapped_corners(&run, "c0");
            mismatches.check_point(&case, "top-left corner", top_left, expected[0]);
            mismatches.check_point(&case, "bottom-right corner", bottom_right, expected[1]);
        }
    }
    mismatches.assert_none("fitted box fits");
}

/// The alignment places both rectangles of `applyBoxFit`: the destination
/// at `alignment.inscribe(destination, box)` and the source at
/// `alignment.inscribe(source, child)`.
pub(super) fn harness_fitted_box_alignment_places_the_fitted_child() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, BoxFit, Alignment, (f64, f64), [(f64, f64); 2]); 5] = [
        // destination 100×100 at the left
        (
            "contain, top left",
            BoxFit::Contain,
            Alignment::TOP_LEFT,
            (40.0, 40.0),
            [(0.0, 0.0), (100.0, 100.0)],
        ),
        // destination 100×100 at x 200 − 100
        (
            "contain, bottom right",
            BoxFit::Contain,
            Alignment::BOTTOM_RIGHT,
            (40.0, 40.0),
            [(100.0, 0.0), (200.0, 100.0)],
        ),
        // source 200×100 at the child's left
        (
            "cover, top left",
            BoxFit::Cover,
            Alignment::TOP_LEFT,
            (400.0, 100.0),
            [(0.0, 0.0), (400.0, 100.0)],
        ),
        // source at the child's right, x 400 − 200
        (
            "cover, bottom right",
            BoxFit::Cover,
            Alignment::BOTTOM_RIGHT,
            (400.0, 100.0),
            [(-200.0, 0.0), (200.0, 100.0)],
        ),
        // 40×40 at (200 − 40, 100 − 40)
        (
            "none, bottom right",
            BoxFit::None,
            Alignment::BOTTOM_RIGHT,
            (40.0, 40.0),
            [(160.0, 60.0), (200.0, 100.0)],
        ),
    ];
    for (name, fit, alignment, (width, height), expected) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderFittedBox::new(
                    fit,
                    alignment,
                    Clip::None,
                ))),
                vec![leaf(width, height)],
            ),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
        );
        let [top_left, bottom_right] = mapped_corners(&run, "c0");
        mismatches.check_point(name, "top-left corner", top_left, expected[0]);
        mismatches.check_point(name, "bottom-right corner", bottom_right, expected[1]);
    }
    mismatches.assert_none("fitted box alignment");
}

// ============================================================================
// Single-child sizing boxes
// ============================================================================

fn fraction(value: f64) -> FractionFactor {
    FractionFactor::try_new(value).expect("a finite, non-negative factor")
}

/// `RenderFractionallySizedBox._getInnerConstraints`: a factor makes the
/// child's axis tight to `max · factor`; an axis without one passes the
/// constraints through. The box takes `constraints.constrain(child)` and
/// places the child at `alignment.alongOffset(size − child)`.
pub(super) fn harness_fractionally_sized_box_sizes_and_aligns_its_child() {
    let mut mismatches = Mismatches::default();
    let cases: [(
        &str,
        RenderFractionallySizedBox,
        BoxConstraints,
        Size,
        (Offset, Size),
    ); 5] = [
        (
            // child (200·0.5, 100·0.25) = 100×25, centred at (50, 37.5)
            "both factors, centered",
            RenderFractionallySizedBox::new()
                .with_width_factor(fraction(0.5))
                .with_height_factor(fraction(0.25)),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
            Size::new(200.0, 100.0),
            placed(50.0, 37.5, 100.0, 25.0),
        ),
        (
            "both factors, top left",
            RenderFractionallySizedBox::new()
                .with_width_factor(fraction(0.5))
                .with_height_factor(fraction(0.25))
                .with_alignment(Alignment::TOP_LEFT),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
            Size::new(200.0, 100.0),
            placed(0.0, 0.0, 100.0, 25.0),
        ),
        (
            // at (200 − 100, 100 − 25)
            "both factors, bottom right",
            RenderFractionallySizedBox::new()
                .with_width_factor(fraction(0.5))
                .with_height_factor(fraction(0.25))
                .with_alignment(Alignment::BOTTOM_RIGHT),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
            Size::new(200.0, 100.0),
            placed(100.0, 75.0, 100.0, 25.0),
        ),
        (
            // width tight 200·0.5; height loose, the leaf keeps 30; the box
            // takes the child's size under loose constraints
            "width factor, loose",
            RenderFractionallySizedBox::new().with_width_factor(fraction(0.5)),
            BoxConstraints::loose(Size::new(200.0, 100.0)),
            Size::new(100.0, 30.0),
            placed(0.0, 0.0, 100.0, 30.0),
        ),
        (
            // a factor above 1 overflows: 100·1.5 = 150 in a 100-tall box,
            // centred at (100 − 150)/2
            "height factor 1.5, tight",
            RenderFractionallySizedBox::new().with_height_factor(fraction(1.5)),
            BoxConstraints::tight(Size::new(200.0, 100.0)),
            Size::new(200.0, 100.0),
            placed(0.0, -25.0, 200.0, 150.0),
        ),
    ];
    for (name, render, constraints, size, child) in cases {
        let run = frame(
            over(box_node(Mounted::new(render)), vec![leaf(30.0, 30.0)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], child);
    }
    mismatches.assert_none("fractionally sized box");
}

/// `RenderRotatedBox`: an odd number of quarter turns lays the child out
/// under flipped constraints and reports its size flipped; the paint
/// transform is `translate(size/2) · rotate(turns·90°) · translate(−child/2)`,
/// with `turns` taken modulo 4 (Dart's `%` is never negative, so −1 is 3).
/// A 60×40 child's corners under a quarter turn clockwise: its top-left goes
/// to the box's top-right.
pub(super) fn harness_rotated_box_turns_swap_size_and_rotate_its_child() {
    let mut mismatches = Mismatches::default();
    let cases: [(i32, Size, [(f64, f64); 2]); 6] = [
        (0, Size::new(60.0, 40.0), [(0.0, 0.0), (60.0, 40.0)]),
        (1, Size::new(40.0, 60.0), [(40.0, 0.0), (0.0, 60.0)]),
        (2, Size::new(60.0, 40.0), [(60.0, 40.0), (0.0, 0.0)]),
        (3, Size::new(40.0, 60.0), [(0.0, 60.0), (40.0, 0.0)]),
        (-1, Size::new(40.0, 60.0), [(0.0, 60.0), (40.0, 0.0)]),
        (5, Size::new(40.0, 60.0), [(40.0, 0.0), (0.0, 60.0)]),
    ];
    for (turns, size, corners) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderRotatedBox::new(turns))),
                vec![leaf(60.0, 40.0)],
            ),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
        );
        let case = format!("{turns} turns");
        mismatches.check(&case, "box size", run.box_geometry(run.root()), size);
        mismatches.check(
            &case,
            "child size",
            run.box_geometry(run.id("c0")),
            Size::new(60.0, 40.0),
        );
        let [top_left, bottom_right] = mapped_corners(&run, "c0");
        mismatches.check_point(&case, "child top-left", top_left, corners[0]);
        mismatches.check_point(&case, "child bottom-right", bottom_right, corners[1]);
    }
    // Flipped constraints: under [0, 50] × [0, 200] a quarter turn hands the
    // child [0, 200] × [0, 50], so a 60×100 leaf becomes 60×50 and the box
    // reports 50×60.
    let run = frame(
        over(
            box_node(Mounted::new(RenderRotatedBox::new(1))),
            vec![leaf(60.0, 100.0)],
        ),
        BoxConstraints::loose(Size::new(50.0, 200.0)),
    );
    mismatches.check(
        "flipped constraints",
        "child size",
        run.box_geometry(run.id("c0")),
        Size::new(60.0, 50.0),
    );
    mismatches.check(
        "flipped constraints",
        "box size",
        run.box_geometry(run.root()),
        Size::new(50.0, 60.0),
    );
    mismatches.assert_none("rotated box");
}

/// `UnconstrainedBox`'s render object: `constrained_axis` keeps the incoming
/// constraints on that axis and drops them on the other (Flutter's
/// `heightUnconstrained` for a horizontal axis, `widthUnconstrained` for a
/// vertical one, `unconstrained` for none). The box takes
/// `constraints.constrain(child)` and places the child at
/// `alignment.alongOffset(size − child)`, negative when it overflows.
pub(super) fn harness_constraints_transform_box_drops_the_free_axes() {
    let mut mismatches = Mismatches::default();
    let tight = BoxConstraints::tight(Size::new(100.0, 100.0));
    let cases: [(
        &str,
        Option<Axis>,
        Alignment,
        BoxConstraints,
        Size,
        (Offset, Size),
    ); 6] = [
        // child keeps 150×30; ((100−150)/2, (100−30)/2)
        (
            "no axis, centered",
            None,
            Alignment::CENTER,
            tight,
            Size::new(100.0, 100.0),
            placed(-25.0, 35.0, 150.0, 30.0),
        ),
        // width held to 100
        (
            "horizontal",
            Some(Axis::Horizontal),
            Alignment::CENTER,
            tight,
            Size::new(100.0, 100.0),
            placed(0.0, 35.0, 100.0, 30.0),
        ),
        // height held to 100
        (
            "vertical",
            Some(Axis::Vertical),
            Alignment::CENTER,
            tight,
            Size::new(100.0, 100.0),
            placed(-25.0, 0.0, 150.0, 100.0),
        ),
        (
            "no axis, top left",
            None,
            Alignment::TOP_LEFT,
            tight,
            Size::new(100.0, 100.0),
            placed(0.0, 0.0, 150.0, 30.0),
        ),
        // (100 − 150, 100 − 30)
        (
            "no axis, bottom right",
            None,
            Alignment::BOTTOM_RIGHT,
            tight,
            Size::new(100.0, 100.0),
            placed(-50.0, 70.0, 150.0, 30.0),
        ),
        // the box shrinks to constrain(150×30) = 100×30
        (
            "no axis, loose",
            None,
            Alignment::CENTER,
            BoxConstraints::loose(Size::new(100.0, 100.0)),
            Size::new(100.0, 30.0),
            placed(-25.0, 0.0, 150.0, 30.0),
        ),
    ];
    for (name, axis, alignment, constraints, size, child) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderConstraintsTransformBox::new(
                    alignment,
                    axis,
                    Clip::None,
                ))),
                vec![leaf(150.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], child);
    }
    mismatches.assert_none("constraints transform box");
}

/// `RenderConstrainedBox`: the child is laid out under
/// `additional.enforce(constraints)`, the additional constraints clamped
/// into the incoming ones, and the box takes the child's size.
pub(super) fn harness_constrained_box_enforces_its_constraints_within_the_parents() {
    let mut mismatches = Mismatches::default();
    let loose = BoxConstraints::loose(Size::new(200.0, 200.0));
    let cases: [(&str, BoxConstraints, BoxConstraints, (f64, f64), Size); 5] = [
        // a 100×100 leaf held to the finite maximum 60×40
        (
            "finite max",
            BoxConstraints::new(0.0, 60.0, 0.0, 40.0),
            loose,
            (100.0, 100.0),
            Size::new(60.0, 40.0),
        ),
        // a 10×10 leaf raised to the minimum 50×20
        (
            "finite min",
            BoxConstraints::new(50.0, 60.0, 20.0, 40.0),
            loose,
            (10.0, 10.0),
            Size::new(50.0, 20.0),
        ),
        // a maximum above the parent's is clamped to 200
        (
            "max above the parent's",
            BoxConstraints::new(0.0, 300.0, 0.0, 300.0),
            loose,
            (250.0, 250.0),
            Size::new(200.0, 200.0),
        ),
        // a minimum above the parent's maximum is clamped to 200
        (
            "min above the parent's max",
            BoxConstraints::new(300.0, 400.0, 300.0, 400.0),
            loose,
            (10.0, 10.0),
            Size::new(200.0, 200.0),
        ),
        // tight incoming constraints win over the additional maximum
        (
            "tight parent",
            BoxConstraints::new(0.0, 60.0, 0.0, 40.0),
            BoxConstraints::tight(Size::new(100.0, 100.0)),
            (10.0, 10.0),
            Size::new(100.0, 100.0),
        ),
    ];
    for (name, additional, constraints, (width, height), size) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderConstrainedBox::new(additional))),
                vec![leaf(width, height)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child size", run.box_geometry(run.id("c0")), size);
    }
    mismatches.assert_none("constrained box");
}

/// `RenderLimitedBox._limitConstraints`: an unbounded axis gets the maximum
/// `constraints.constrainWidth(limit)` (or height); a bounded axis is left
/// as it is. The limit is a maximum only, so a smaller child keeps its size.
pub(super) fn harness_limited_box_caps_only_its_unbounded_axes() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, RenderLimitedBox, BoxConstraints, (f64, f64), Size); 6] = [
        (
            "width, unbounded width",
            RenderLimitedBox::width(50.0),
            BoxConstraints::new(0.0, INF, 0.0, 200.0),
            (300.0, 300.0),
            Size::new(50.0, 200.0),
        ),
        (
            "height, unbounded height",
            RenderLimitedBox::height(50.0),
            BoxConstraints::new(0.0, 200.0, 0.0, INF),
            (300.0, 300.0),
            Size::new(200.0, 50.0),
        ),
        (
            "both, unbounded",
            RenderLimitedBox::both(50.0, 60.0),
            BoxConstraints::new(0.0, INF, 0.0, INF),
            (300.0, 300.0),
            Size::new(50.0, 60.0),
        ),
        // bounded on both axes: the limit does nothing, 300 is held to 200
        (
            "both, bounded",
            RenderLimitedBox::both(50.0, 60.0),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            (300.0, 300.0),
            Size::new(200.0, 200.0),
        ),
        (
            "width, smaller child",
            RenderLimitedBox::width(50.0),
            BoxConstraints::new(0.0, INF, 0.0, 200.0),
            (30.0, 30.0),
            Size::new(30.0, 30.0),
        ),
        // constrainWidth(50) under min width 80 is 80
        (
            "width below the minimum",
            RenderLimitedBox::width(50.0),
            BoxConstraints::new(80.0, INF, 0.0, 200.0),
            (300.0, 300.0),
            Size::new(80.0, 200.0),
        ),
    ];
    for (name, limited, constraints, (width, height), size) in cases {
        let run = frame(
            over(box_node(Mounted::new(limited)), vec![leaf(width, height)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child size", run.box_geometry(run.id("c0")), size);
    }
    mismatches.assert_none("limited box");
}

/// The predicted baseline is asked under the limits the layout applies: a line centred in a box
/// 50 high at most stands below 20 px of room, not at the top of an unbounded height.
pub(super) fn harness_limited_box_predicts_the_baseline_it_lays_out() {
    let constraints = BoxConstraints::new(0.0, 200.0, 0.0, INF);
    let line = box_node(SizedBaselineProbe {
        box_size: Size::new(30.0, 10.0),
        alphabetic_offset: Some(8.0),
    });
    let mut run = frame(
        over(
            box_node(Mounted::new(RenderLimitedBox::height(50.0))),
            vec![box_node(Mounted::new(RenderAlign::new(Alignment::CENTER))).child(line)],
        ),
        constraints,
    );
    let root = run.root();
    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
        Some(20.0 + 8.0)
    );
    run.check_predictions()
        .expect("every prediction agrees with the layout");
}

/// `RenderAspectRatio._applyAspectRatio`: tight constraints win; otherwise
/// width = max width (or, unbounded, height = max height and width =
/// height·ratio), height = width/ratio, then each maximum and minimum is
/// applied in turn, recomputing the other side, and the result constrained.
pub(super) fn harness_aspect_ratio_solves_its_size_from_the_constraints() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, f64, BoxConstraints, Size); 6] = [
        (
            "tight",
            3.0,
            BoxConstraints::tight(Size::new(100.0, 50.0)),
            Size::new(100.0, 50.0),
        ),
        // 200 wide, 200/2 tall
        (
            "loose, wide ratio",
            2.0,
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(200.0, 100.0),
        ),
        // 200/0.5 = 400 > 200 → height 200, width 200·0.5
        (
            "loose, tall ratio",
            0.5,
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(100.0, 200.0),
        ),
        // 300/2 = 150 > 60 → height 60, width 60·2
        (
            "max height limits",
            2.0,
            BoxConstraints::new(0.0, 300.0, 0.0, 60.0),
            Size::new(120.0, 60.0),
        ),
        // width unbounded: height 100, width 100·2
        (
            "unbounded width",
            2.0,
            BoxConstraints::new(0.0, INF, 0.0, 100.0),
            Size::new(200.0, 100.0),
        ),
        // 100/2 = 50 < min height 80 → height 80, width 160 → constrained to 100
        (
            "min height raises",
            2.0,
            BoxConstraints::new(0.0, 100.0, 80.0, 200.0),
            Size::new(100.0, 80.0),
        ),
    ];
    for (name, ratio, constraints, size) in cases {
        let render =
            RenderAspectRatio::new(AspectRatioFactor::try_new(ratio).expect("a positive ratio"));
        let run = frame(
            over(box_node(Mounted::new(render)), vec![leaf(10.0, 10.0)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child size", run.box_geometry(run.id("c0")), size);
    }
    mismatches.assert_none("aspect ratio");
}

/// `RenderPadding`: the child is laid out under `constraints.deflate(padding)`
/// and placed at `(left, top)`; the box takes `child + padding`, constrained.
pub(super) fn harness_padding_insets_its_child_per_edge() {
    let mut mismatches = Mismatches::default();
    let loose = BoxConstraints::loose(Size::new(200.0, 200.0));
    let cases: [(&str, RenderPadding, BoxConstraints, Size, (Offset, Size)); 5] = [
        // horizontal 10, vertical 5: 30 + 20 by 30 + 10
        (
            "symmetric",
            RenderPadding::symmetric(10.0, 5.0),
            loose,
            Size::new(50.0, 40.0),
            placed(10.0, 5.0, 30.0, 30.0),
        ),
        // top 1, right 2, bottom 3, left 4: 30 + 6 by 30 + 4
        (
            "each edge",
            RenderPadding::new(EdgeInsets::new(1.0, 2.0, 3.0, 4.0)),
            loose,
            Size::new(36.0, 34.0),
            placed(4.0, 1.0, 30.0, 30.0),
        ),
        (
            "only left",
            RenderPadding::new(EdgeInsets::only_left(7.0)),
            loose,
            Size::new(37.0, 30.0),
            placed(7.0, 0.0, 30.0, 30.0),
        ),
        (
            "only bottom",
            RenderPadding::new(EdgeInsets::only_bottom(7.0)),
            loose,
            Size::new(30.0, 37.0),
            placed(0.0, 0.0, 30.0, 30.0),
        ),
        // tight 100×100 deflated to (100 − 6, 100 − 4)
        (
            "each edge, tight",
            RenderPadding::new(EdgeInsets::new(1.0, 2.0, 3.0, 4.0)),
            BoxConstraints::tight(Size::new(100.0, 100.0)),
            Size::new(100.0, 100.0),
            placed(4.0, 1.0, 94.0, 96.0),
        ),
    ];
    for (name, padding, constraints, size, child) in cases {
        let run = frame(
            over(box_node(Mounted::new(padding)), vec![leaf(30.0, 30.0)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], child);
    }
    mismatches.assert_none("padding");
}

// ============================================================================
// Paint-only transforms
// ============================================================================

/// `RenderTransform` and `RenderFractionalTranslation` leave layout alone:
/// the box is its child's size and the child's offset stays zero. What
/// moves is paint and hit testing: the child's origin lands at the
/// transformed point, a hit inside the moved child finds it, and a hit
/// where the child no longer is finds nothing.
pub(super) fn harness_transform_and_fractional_translation_move_only_paint() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, TreeNode, (f64, f64), (f64, f64), (f64, f64)); 3] = [
        // translate(50, 10): origin at (50, 10); (60, 20) is child (10, 10)
        (
            "translate",
            box_node(Mounted::new(RenderTransform::translate(50.0, 10.0))),
            (50.0, 10.0),
            (60.0, 20.0),
            (5.0, 5.0),
        ),
        // scale ×2 about the centre (20, 20): x' = 2·x − 20, so the child
        // spans (−20, −20)…(60, 60); (55, 55) is child (37.5, 37.5)
        (
            "scale about the centre",
            box_node(Mounted::new(RenderTransform::uniform_scale(2.0))),
            (-20.0, -20.0),
            (55.0, 55.0),
            (75.0, 75.0),
        ),
        // fraction (0.5, 0.25) of 40×40: origin at (20, 10)
        (
            "fractional translation",
            box_node(Mounted::new(RenderFractionalTranslation::translated(
                TranslationFraction::new(0.5, 0.25),
            ))),
            (20.0, 10.0),
            (50.0, 45.0),
            (5.0, 5.0),
        ),
    ];
    for (name, node, origin, inside, outside) in cases {
        let run = frame(
            over(node, vec![leaf(40.0, 40.0)]),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
        );
        let child = run.id("c0");
        mismatches.check(
            name,
            "box size",
            run.box_geometry(run.root()),
            Size::new(40.0, 40.0),
        );
        mismatches.check(
            name,
            "child",
            placements(&run, 1)[0],
            (Offset::ZERO, Size::new(40.0, 40.0)),
        );
        let [top_left, _] = mapped_corners(&run, "c0");
        mismatches.check_point(name, "painted origin", top_left, origin);
        mismatches.check(
            name,
            "hit inside the moved child",
            run.hit_first(inside.0, inside.1),
            Some(child),
        );
        mismatches.check(
            name,
            "hit outside it",
            run.hit_first(outside.0, outside.1),
            None,
        );
    }
    mismatches.assert_none("paint-only transforms");
}

// ============================================================================
// RenderFlex as `ListBody` sets it up
// ============================================================================

/// The flex of a `ListBody` widget: as long as its children, each stretched across it, begun at the
/// edge `direction` comes from.
fn list(direction: AxisDirection) -> RenderFlex {
    match direction {
        AxisDirection::TopToBottom => RenderFlex::column(),
        AxisDirection::BottomToTop => {
            RenderFlex::column().with_vertical_direction(VerticalDirection::Up)
        }
        AxisDirection::LeftToRight => RenderFlex::row(),
        AxisDirection::RightToLeft => RenderFlex::row().with_text_direction(TextDirection::Rtl),
    }
    .with_main_axis_size(MainAxisSize::Min)
    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
}

/// Each child is as wide as the list may be and takes what it needs along it. A list held longer than
/// its children keeps them at the edge it begins at.
pub(super) fn harness_flex_as_a_list_stacks_its_children_along_each_direction() {
    let mut mismatches = Mismatches::default();
    let vertical = BoxConstraints::new(0.0, 100.0, 0.0, INF);
    let horizontal = BoxConstraints::new(0.0, INF, 0.0, 50.0);
    let cases: [(
        &str,
        AxisDirection,
        BoxConstraints,
        Size,
        [(Offset, Size); 3],
    ); 5] = [
        (
            // heights 20 + 10 + 30 = 60; widths tight to 100; y = 0, 20, 30
            "top to bottom",
            AxisDirection::TopToBottom,
            vertical,
            Size::new(100.0, 60.0),
            [
                placed(0.0, 0.0, 100.0, 20.0),
                placed(0.0, 20.0, 100.0, 10.0),
                placed(0.0, 30.0, 100.0, 30.0),
            ],
        ),
        (
            // y = 60 − 20, 60 − 30, 60 − 60
            "bottom to top",
            AxisDirection::BottomToTop,
            vertical,
            Size::new(100.0, 60.0),
            [
                placed(0.0, 40.0, 100.0, 20.0),
                placed(0.0, 30.0, 100.0, 10.0),
                placed(0.0, 0.0, 100.0, 30.0),
            ],
        ),
        (
            // widths 30 + 50 + 40 = 120; heights tight to 50; x = 0, 30, 80
            "left to right",
            AxisDirection::LeftToRight,
            horizontal,
            Size::new(120.0, 50.0),
            [
                placed(0.0, 0.0, 30.0, 50.0),
                placed(30.0, 0.0, 50.0, 50.0),
                placed(80.0, 0.0, 40.0, 50.0),
            ],
        ),
        (
            // x = 120 − 30, 120 − 80, 120 − 120
            "right to left",
            AxisDirection::RightToLeft,
            horizontal,
            Size::new(120.0, 50.0),
            [
                placed(90.0, 0.0, 30.0, 50.0),
                placed(40.0, 0.0, 50.0, 50.0),
                placed(0.0, 0.0, 40.0, 50.0),
            ],
        ),
        (
            // the box grows to the minimum height 100, and the list begins at its
            // bottom edge: y = 80, 70, 40
            "bottom to top under a minimum height",
            AxisDirection::BottomToTop,
            BoxConstraints::new(0.0, 100.0, 100.0, INF),
            Size::new(100.0, 100.0),
            [
                placed(0.0, 80.0, 100.0, 20.0),
                placed(0.0, 70.0, 100.0, 10.0),
                placed(0.0, 40.0, 100.0, 30.0),
            ],
        ),
    ];
    for (name, direction, constraints, size, expected) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(list(direction))),
                vec![leaf(30.0, 20.0), leaf(50.0, 10.0), leaf(40.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "children", placements(&run, 3), expected.to_vec());
    }
    mismatches.assert_none("list directions");
}

/// The content sizes of such a flex sum along the main axis and take the maximum
/// along the cross axis, in both forward and reversed directions.
#[test]
fn harness_flex_as_a_list_sums_its_content_along_itself_and_takes_the_widest_across() {
    let mut mismatches = Mismatches::default();
    let vertical = BoxConstraints::new(0.0, 100.0, 0.0, INF);
    let horizontal = BoxConstraints::new(0.0, INF, 0.0, 50.0);
    let cases = [
        // Children are (30, 20), (50, 10), (40, 30):
        // width max = 50, width sum = 120; height max = 30, height sum = 60.
        (
            "top to bottom",
            AxisDirection::TopToBottom,
            vertical,
            50.0,
            60.0,
        ),
        (
            "bottom to top",
            AxisDirection::BottomToTop,
            vertical,
            50.0,
            60.0,
        ),
        (
            "left to right",
            AxisDirection::LeftToRight,
            horizontal,
            120.0,
            30.0,
        ),
        (
            "right to left",
            AxisDirection::RightToLeft,
            horizontal,
            120.0,
            30.0,
        ),
    ];
    for (name, direction, constraints, expected_w, expected_h) in cases {
        let mut run = frame(
            over(
                box_node(Mounted::new(list(direction))),
                vec![leaf(30.0, 20.0), leaf(50.0, 10.0), leaf(40.0, 30.0)],
            ),
            constraints,
        );
        let root = run.root();
        mismatches.check(
            name,
            "min_intrinsic_width",
            run.min_intrinsic_width(root, INF),
            expected_w,
        );
        mismatches.check(
            name,
            "max_intrinsic_width",
            run.max_intrinsic_width(root, INF),
            expected_w,
        );
        mismatches.check(
            name,
            "min_intrinsic_height",
            run.min_intrinsic_height(root, INF),
            expected_h,
        );
        mismatches.check(
            name,
            "max_intrinsic_height",
            run.max_intrinsic_height(root, INF),
            expected_h,
        );
    }
    mismatches.assert_none("list intrinsics");
}

// ============================================================================
// RenderFlow
// ============================================================================

/// A flow delegate whose every answer depends on what the flow hands it: the
/// size it asks for, child `i` tight at `(10·(i+1), max_height/4)`, and child
/// `i` painted at `(i·step, flow height − child height)`, scaled by `scale`.
#[derive(Debug)]
struct BottomRowFlow {
    size: Size,
    step: f64,
    scale: f64,
}

impl FlowDelegate for BottomRowFlow {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        self.size
    }

    fn constraints_for_child(&self, index: usize, constraints: BoxConstraints) -> BoxConstraints {
        let width = 10.0 * f64::from(u32::try_from(index + 1).expect("a small child index"));
        BoxConstraints::tight(Size::new(width, constraints.max_height / 4.0))
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        let height = context.size().height;
        for index in 0..context.child_count() {
            let child = context.child_size(index);
            let x = self.step * f64::from(u32::try_from(index).expect("a small child index"));
            let transform = Matrix4::translation(x, height - child.height * self.scale, 0.0)
                * Matrix4::scaling(self.scale, self.scale, 1.0);
            context.paint_child(index, transform);
        }
    }

    fn should_relayout(&self, old_delegate: &dyn FlowDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.size != self.size)
    }

    fn should_repaint(&self, old_delegate: &dyn FlowDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.step != self.step || old.scale != self.scale)
    }
}

/// `RenderFlow`: the box is `constraints.constrain(delegate.getSize(c))`;
/// child `i` is laid out under `delegate.getConstraintsForChild(i, c)` and
/// left at the origin; where it shows is the transform `paintChildren` gives
/// it, which reads the flow's size and the child's.
pub(super) fn harness_flow_sizes_constrains_and_paints_by_its_delegate() {
    let mut mismatches = Mismatches::default();
    let cases: [(
        &str,
        BottomRowFlow,
        BoxConstraints,
        Size,
        [Size; 3],
        [[(f64, f64); 2]; 3],
    ); 4] = [
        (
            // size (120, 80) fits; children (10·(i+1), 200/4 = 50);
            // painted at (40·i, 80 − 50)
            "loose",
            BottomRowFlow {
                size: Size::new(120.0, 80.0),
                step: 40.0,
                scale: 1.0,
            },
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(120.0, 80.0),
            [
                Size::new(10.0, 50.0),
                Size::new(20.0, 50.0),
                Size::new(30.0, 50.0),
            ],
            [
                [(0.0, 30.0), (10.0, 80.0)],
                [(40.0, 30.0), (60.0, 80.0)],
                [(80.0, 30.0), (110.0, 80.0)],
            ],
        ),
        (
            // the asked size is constrained to (100, 60); children
            // (10·(i+1), 60/4 = 15) painted at (40·i, 60 − 15)
            "tight",
            BottomRowFlow {
                size: Size::new(120.0, 80.0),
                step: 40.0,
                scale: 1.0,
            },
            BoxConstraints::tight(Size::new(100.0, 60.0)),
            Size::new(100.0, 60.0),
            [
                Size::new(10.0, 15.0),
                Size::new(20.0, 15.0),
                Size::new(30.0, 15.0),
            ],
            [
                [(0.0, 45.0), (10.0, 60.0)],
                [(40.0, 45.0), (60.0, 60.0)],
                [(80.0, 45.0), (110.0, 60.0)],
            ],
        ),
        (
            // (300, 300) asked under a 200 maximum: (200, 200);
            // children 50 tall painted at y 200 − 50
            "asks for more than the maximum",
            BottomRowFlow {
                size: Size::new(300.0, 300.0),
                step: 25.0,
                scale: 1.0,
            },
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(200.0, 200.0),
            [
                Size::new(10.0, 50.0),
                Size::new(20.0, 50.0),
                Size::new(30.0, 50.0),
            ],
            [
                [(0.0, 150.0), (10.0, 200.0)],
                [(25.0, 150.0), (45.0, 200.0)],
                [(50.0, 150.0), (80.0, 200.0)],
            ],
        ),
        (
            // scaled ×2 in paint only: sizes as "loose", corners at
            // (40·i, 80 − 2·50) and (40·i + 2·w, 80)
            "paint transform scales",
            BottomRowFlow {
                size: Size::new(120.0, 80.0),
                step: 40.0,
                scale: 2.0,
            },
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(120.0, 80.0),
            [
                Size::new(10.0, 50.0),
                Size::new(20.0, 50.0),
                Size::new(30.0, 50.0),
            ],
            [
                [(0.0, -20.0), (20.0, 80.0)],
                [(40.0, -20.0), (80.0, 80.0)],
                [(80.0, -20.0), (140.0, 80.0)],
            ],
        ),
    ];
    for (name, delegate, constraints, size, child_sizes, corners) in cases {
        let run = frame(
            over(
                box_node(RenderFlow::new(Rc::new(delegate))),
                vec![leaf(5.0, 5.0), leaf(5.0, 5.0), leaf(5.0, 5.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        for (index, label) in LABELS[..3].iter().enumerate() {
            let id = run.id(label);
            mismatches.check(name, label, run.box_geometry(id), child_sizes[index]);
            mismatches.check(name, "layout offset", run.offset(id), Offset::ZERO);
            let [top_left, bottom_right] = mapped_corners(&run, label);
            mismatches.check_point(name, "top left", top_left, corners[index][0]);
            mismatches.check_point(name, "bottom right", bottom_right, corners[index][1]);
        }
    }
    mismatches.assert_none("flow delegate");
}

// ============================================================================
// RenderTable
// ============================================================================

/// A leaf whose minimum intrinsic width is less than its maximum, laid out at
/// `constraints.constrain(max_width, height)`: a cell a table may shrink.
#[derive(Debug)]
struct NarrowableLeaf {
    min_width: f64,
    max_width: f64,
    height: f64,
}

impl Inspect for NarrowableLeaf {
    fn kind(&self) -> &'static str {
        "NarrowableLeaf"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for NarrowableLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx
            .constraints()
            .constrain(Size::new(self.max_width, self.height)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(constraints.constrain(Size::new(self.max_width, self.height)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.min_width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.max_width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.height)
    }
}

/// A leaf that keeps its area: at a width `w`, up to its largest, it is `area / w` tall, and its
/// alphabetic baseline is its bottom edge. Its intrinsic widths are
/// `min_width` and `max_width` at an unbounded height and `area / h` at a
/// height `h`, so a table that measures a column at a finite height sees a
/// different width. Laid out at `constraints.constrain_width(max_width)`.
#[derive(Debug)]
struct AreaLeaf {
    min_width: f64,
    max_width: f64,
    area: f64,
    laid_out_height: f64,
}

impl AreaLeaf {
    fn size(&self, constraints: BoxConstraints) -> Size {
        let width = constraints.constrain_width(self.max_width);
        constraints.constrain(Size::new(width, self.area / width))
    }

    fn width_at(&self, height: f64, unbounded: f64) -> f64 {
        if height.is_finite() {
            self.area / height
        } else {
            unbounded
        }
    }
}

impl Inspect for AreaLeaf {
    fn kind(&self) -> &'static str {
        "AreaLeaf"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for AreaLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let size = self.size(*ctx.constraints());
        self.laid_out_height = size.height;
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.size(constraints))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.width_at(height, self.min_width))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.width_at(height, self.max_width))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.area / width.min(self.max_width))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.area / width.min(self.max_width))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => Some(self.laid_out_height),
            TextBaseline::Ideographic => None,
        })
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => Some(self.size(constraints).height),
            TextBaseline::Ideographic => None,
        })
    }
}

/// `RenderTable._computeColumnWidths`, one row of three cells whose intrinsic
/// widths are 30, 50 and 20 (heights 10, 20, 15): each column starts at its
/// maximum intrinsic width (a flex column's is 0, a fraction's is
/// `fraction · max width`, 0 when the width is unbounded); with flex columns
/// and `tableWidth < target`, the target being the maximum width or, when it
/// is unbounded, the minimum, each flex column grows to
/// `(target − unflexed) · flex / totalFlex` unless it is already wider; with
/// none and `tableWidth < minWidth` every
/// column grows by `(minWidth − tableWidth) / columns`; past the maximum the
/// flex columns shrink first, then every column above its minimum shrinks by
/// `deficit / availableColumns` in rounds. A cell is laid out at its column's
/// width, the row is as tall as its tallest cell, and the box is
/// `constrain(Σ widths, Σ rows)`. Right-to-left puts column 0 at the right.
/// A `max` or `min` folds its operands' widths and flex factors the same way,
/// and a flex on either operand passes through when the other has none.
pub(super) fn harness_table_resolves_each_column_width_kind() {
    let mut mismatches = Mismatches::default();
    let at_most_300 = BoxConstraints::new(0.0, 300.0, 0.0, INF);
    let cases: [(
        &str,
        [TrackSize; 3],
        TextDirection,
        BoxConstraints,
        Size,
        [f64; 3],
        [f64; 3],
    ); 10] = [
        (
            // unflexed 60; remaining 300 − 60 = 240 split 1:2 → 80, 160
            "fixed and two flexes",
            [
                TrackSize::Fixed(60.0),
                TrackSize::Flex(1.0),
                TrackSize::Flex(2.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 60.0, 140.0],
            [60.0, 80.0, 160.0],
        ),
        (
            // the same widths from the right edge: 300 − 60, 240 − 80, 0
            "fixed and two flexes, right to left",
            [
                TrackSize::Fixed(60.0),
                TrackSize::Flex(1.0),
                TrackSize::Flex(2.0),
            ],
            TextDirection::Rtl,
            at_most_300,
            Size::new(300.0, 20.0),
            [240.0, 160.0, 0.0],
            [60.0, 80.0, 160.0],
        ),
        (
            // intrinsic 30, fraction 0.25 · 300 = 75; the flex column takes
            // 300 − 105 = 195
            "intrinsic, fraction and flex",
            [
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fraction(0.25),
                TrackSize::Flex(1.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 30.0, 105.0],
            [30.0, 75.0, 195.0],
        ),
        (
            // unflexed 200; each flexing intrinsic column's share is
            // (300 − 200)/2 = 50: column 1 is already 50, column 2 grows
            // from 20
            "flexing intrinsic columns keep their floor",
            [
                TrackSize::Fixed(200.0),
                TrackSize::Intrinsic { flex: Some(1.0) },
                TrackSize::Intrinsic { flex: Some(1.0) },
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 200.0, 250.0],
            [200.0, 50.0, 50.0],
        ),
        (
            // no flex and 150 < minimum 210: each grows by 60/3 = 20
            "no flex under a minimum width",
            [
                TrackSize::Fixed(40.0),
                TrackSize::Fixed(50.0),
                TrackSize::Fixed(60.0),
            ],
            TextDirection::Ltr,
            BoxConstraints::new(210.0, 300.0, 0.0, INF),
            Size::new(210.0, 20.0),
            [0.0, 60.0, 130.0],
            [60.0, 70.0, 80.0],
        ),
        (
            // max of fixed 100 and 0.25 · 300 = 75 is 100; min of fixed 100
            // and 0.1 · 300 = 30 is 30; the flex column takes 300 − 130
            "max and min combinators",
            [
                TrackSize::max(TrackSize::Fixed(100.0), TrackSize::Fraction(0.25)),
                TrackSize::min(TrackSize::Fixed(100.0), TrackSize::Fraction(0.1)),
                TrackSize::Flex(1.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 100.0, 130.0],
            [100.0, 30.0, 170.0],
        ),
        (
            // flex max(1, 3) = 3 and min(1, 3) = 1 beside a flex of 2: the
            // 300 split 3:1:2
            "the combinators fold their operands' flex",
            [
                TrackSize::max(TrackSize::Flex(1.0), TrackSize::Flex(3.0)),
                TrackSize::min(TrackSize::Flex(1.0), TrackSize::Flex(3.0)),
                TrackSize::Flex(2.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 150.0, 200.0],
            [150.0, 50.0, 100.0],
        ),
        (
            // a flex on either side of a combinator passes through: columns
            // 0 and 1 flex 1 each and share 300 − 60
            "one operand's flex passes through a combinator",
            [
                TrackSize::max(TrackSize::Fixed(20.0), TrackSize::Flex(1.0)),
                TrackSize::min(TrackSize::Flex(1.0), TrackSize::Fixed(20.0)),
                TrackSize::Fixed(60.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 120.0, 240.0],
            [120.0, 120.0, 60.0],
        ),
        (
            // shares of 300 − 200 are 25 and 75; column 1 keeps its 50, so
            // the table is 325 and the shrink takes 25 from the flexes:
            // column 1 is at its minimum, column 2 goes 75 → 50
            "a flexing column wider than its share keeps its width",
            [
                TrackSize::Fixed(200.0),
                TrackSize::Intrinsic { flex: Some(1.0) },
                TrackSize::Flex(3.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 200.0, 250.0],
            [200.0, 50.0, 50.0],
        ),
        (
            // a fraction of an unbounded width is 0, and flex columns grow
            // only toward the minimum width, here 0
            "an unbounded width",
            [
                TrackSize::Fraction(0.5),
                TrackSize::Flex(1.0),
                TrackSize::Fixed(40.0),
            ],
            TextDirection::Ltr,
            BoxConstraints::new(0.0, INF, 0.0, INF),
            Size::new(40.0, 20.0),
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 40.0],
        ),
    ];
    for (name, widths, direction, constraints, size, lefts, expected_widths) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(
                    RenderTable::new(widths).with_text_direction(direction),
                )),
                vec![leaf(30.0, 10.0), leaf(50.0, 20.0), leaf(20.0, 15.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(
            name,
            "cells",
            placements(&run, 3),
            vec![
                placed(lefts[0], 0.0, expected_widths[0], 10.0),
                placed(lefts[1], 0.0, expected_widths[1], 20.0),
                placed(lefts[2], 0.0, expected_widths[2], 15.0),
            ],
        );
    }
    mismatches.assert_none("table column widths");
}

/// `RenderTable._computeColumnWidths` past the maximum width, over cells
/// whose minimum intrinsic width is below their maximum, and what the table
/// predicts with the same widths: its intrinsic widths (the sums of its
/// columns' minimum and maximum widths), its dry layout, its minimum
/// intrinsic height at the maximum width and its dry baseline.
///
/// - Shrink with no flex, two rows: `deficit = 280 − 190 = 90` over three
///   available columns. Round one takes 30 from each column above its minimum
///   (120 → 90, 60 → 30; the fixed column has no room) and leaves two
///   columns; round two takes 15 (90 → 75) and stops column 1 at its minimum
///   20 (deficit 15 − 10 = 5); round three takes the last 5 from column 0
///   (75 → 70). Each row is as tall as its tallest cell, the second starting
///   at the first's height.
/// - Flexing columns shrink first, in proportion to their flex: `deficit =
///   180 − 120 = 60` over a total flex of 2. Column 1 takes 30 (60 → 30);
///   column 2 would reach 45, below its minimum 50, so it stops at 50 and
///   leaves the flex (deficit 30 − 10 = 20); the next round gives column 1's
///   flex the whole 20 (30 → 10). The column without flex keeps its 60,
///   which an equal shrink of every column would have narrowed.
/// - A content column is as wide as its widest cell in any row.
/// - Cells that keep an area of 1200 between widths 20 and 60, beside a fixed
///   40 under a maximum of 100: the shrink takes 20 and then 10 from each
///   (60 → 30), so they are 40 tall. A table that took a cell's minimum for
///   its ideal width would make them 20 wide and 60 tall, or 26.67 wide and
///   45 tall when it grows to a width of 100. Baseline cells report their
///   bottom edge, 40; a baseline cell with none sits at 40 and makes the row
///   as tall as itself, 50; the dry layout of the row is the layout's.
/// - A combinator over a content column takes both its ideal and its floor
///   through the operands: `max(40, content)` is 100 wide with a floor of 40,
///   `min(200, content)` 80 with a floor of 10, so the deficit of 60 is shared
///   20 and 20, then 10 and 10.
/// - A fraction's floor is its share of the maximum, so it keeps its 80 when
///   the content column beside it gives up the deficit of 60.
pub(super) fn harness_table_shrinks_columns_to_their_minimums_and_stacks_rows() {
    struct Case {
        name: &'static str,
        table: RenderTable,
        cells: Vec<TreeNode>,
        constraints: BoxConstraints,
        size: Size,
        placements: Vec<(Offset, Size)>,
        intrinsic_widths: (f64, f64),
        min_intrinsic_height: f64,
        dry_baseline: Option<f64>,
    }
    let mut mismatches = Mismatches::default();
    let narrowable = |min_width, max_width, height| {
        box_node(NarrowableLeaf {
            min_width,
            max_width,
            height,
        })
    };
    let area = || {
        box_node(AreaLeaf {
            min_width: 20.0,
            max_width: 60.0,
            area: 1200.0,
            laid_out_height: 0.0,
        })
    };
    let on_baseline = |cell: TreeNode| {
        cell.with_table_parent_data(
            TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Baseline),
        )
    };
    let table = |widths: [TrackSize; 3]| RenderTable::new(widths);
    let area_widths = || {
        [
            TrackSize::Intrinsic { flex: None },
            TrackSize::Intrinsic { flex: None },
            TrackSize::Fixed(40.0),
        ]
    };
    let area_placements = vec![
        placed(0.0, 0.0, 30.0, 40.0),
        placed(30.0, 0.0, 30.0, 40.0),
        placed(60.0, 0.0, 40.0, 10.0),
    ];
    let cases = [
        Case {
            // rows: max(10, 25, 5) = 25, max(8, 30, 12) = 30; intrinsic
            // widths 40 + 20 + 100 and 120 + 60 + 100
            name: "shrink past the maximum",
            table: table([
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fixed(100.0),
            ]),
            cells: vec![
                narrowable(40.0, 120.0, 10.0),
                narrowable(20.0, 60.0, 25.0),
                leaf(10.0, 5.0),
                leaf(10.0, 8.0),
                leaf(10.0, 30.0),
                leaf(10.0, 12.0),
            ],
            constraints: BoxConstraints::new(0.0, 190.0, 0.0, INF),
            size: Size::new(190.0, 55.0),
            placements: vec![
                placed(0.0, 0.0, 70.0, 10.0),
                placed(70.0, 0.0, 20.0, 25.0),
                placed(90.0, 0.0, 100.0, 5.0),
                placed(0.0, 25.0, 70.0, 8.0),
                placed(70.0, 25.0, 20.0, 30.0),
                placed(90.0, 25.0, 100.0, 12.0),
            ],
            intrinsic_widths: (160.0, 280.0),
            min_intrinsic_height: 55.0,
            dry_baseline: None,
        },
        Case {
            name: "flexing columns shrink first, in proportion",
            table: table([
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: Some(1.0) },
                TrackSize::Intrinsic { flex: Some(1.0) },
            ]),
            cells: vec![
                narrowable(20.0, 60.0, 10.0),
                narrowable(0.0, 60.0, 10.0),
                narrowable(50.0, 60.0, 10.0),
            ],
            constraints: BoxConstraints::new(0.0, 120.0, 0.0, INF),
            size: Size::new(120.0, 10.0),
            placements: vec![
                placed(0.0, 0.0, 60.0, 10.0),
                placed(60.0, 0.0, 10.0, 10.0),
                placed(70.0, 0.0, 50.0, 10.0),
            ],
            intrinsic_widths: (70.0, 180.0),
            min_intrinsic_height: 10.0,
            dry_baseline: None,
        },
        Case {
            // the second row's cells are the widest of columns 0 and 1
            name: "the widest cell of a later row",
            table: table([
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fixed(20.0),
            ]),
            cells: vec![
                leaf(10.0, 5.0),
                leaf(10.0, 5.0),
                leaf(10.0, 5.0),
                leaf(40.0, 5.0),
                leaf(30.0, 5.0),
                leaf(10.0, 5.0),
            ],
            constraints: BoxConstraints::new(0.0, 300.0, 0.0, INF),
            size: Size::new(90.0, 10.0),
            placements: vec![
                placed(0.0, 0.0, 40.0, 5.0),
                placed(40.0, 0.0, 30.0, 5.0),
                placed(70.0, 0.0, 20.0, 5.0),
                placed(0.0, 5.0, 40.0, 5.0),
                placed(40.0, 5.0, 30.0, 5.0),
                placed(70.0, 5.0, 20.0, 5.0),
            ],
            intrinsic_widths: (90.0, 90.0),
            min_intrinsic_height: 10.0,
            dry_baseline: None,
        },
        Case {
            name: "cells whose height follows their width",
            table: table(area_widths()),
            cells: vec![area(), area(), leaf(40.0, 10.0)],
            constraints: BoxConstraints::new(0.0, 100.0, 0.0, INF),
            size: Size::new(100.0, 40.0),
            placements: area_placements,
            intrinsic_widths: (80.0, 160.0),
            min_intrinsic_height: 40.0,
            dry_baseline: None,
        },
        Case {
            // the areas report their bottom edges, 40, and the leaf without a baseline has its own, 50
            name: "baseline cells whose height follows their width",
            table: table(area_widths()).with_text_baseline(Some(TextBaseline::Alphabetic)),
            cells: vec![
                on_baseline(area()),
                on_baseline(area()),
                on_baseline(leaf(40.0, 50.0)),
            ],
            constraints: BoxConstraints::new(0.0, 100.0, 0.0, INF),
            size: Size::new(100.0, 50.0),
            placements: vec![
                placed(0.0, 10.0, 30.0, 40.0),
                placed(30.0, 10.0, 30.0, 40.0),
                placed(60.0, 0.0, 40.0, 50.0),
            ],
            intrinsic_widths: (80.0, 160.0),
            min_intrinsic_height: 50.0,
            dry_baseline: Some(50.0),
        },
        Case {
            name: "combinators over a content column",
            table: table([
                TrackSize::max(TrackSize::Fixed(40.0), TrackSize::Intrinsic { flex: None }),
                TrackSize::min(TrackSize::Fixed(200.0), TrackSize::Intrinsic { flex: None }),
                TrackSize::Fixed(50.0),
            ]),
            cells: vec![
                narrowable(20.0, 100.0, 10.0),
                narrowable(10.0, 80.0, 10.0),
                leaf(50.0, 10.0),
            ],
            constraints: BoxConstraints::new(0.0, 170.0, 0.0, INF),
            size: Size::new(170.0, 10.0),
            placements: vec![
                placed(0.0, 0.0, 70.0, 10.0),
                placed(70.0, 0.0, 50.0, 10.0),
                placed(120.0, 0.0, 50.0, 10.0),
            ],
            intrinsic_widths: (100.0, 230.0),
            min_intrinsic_height: 10.0,
            dry_baseline: None,
        },
        Case {
            name: "a fraction keeps its share in a shrink",
            table: table([
                TrackSize::Fraction(0.5),
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fixed(40.0),
            ]),
            cells: vec![
                leaf(10.0, 10.0),
                narrowable(20.0, 100.0, 10.0),
                leaf(40.0, 10.0),
            ],
            constraints: BoxConstraints::new(0.0, 160.0, 0.0, INF),
            size: Size::new(160.0, 10.0),
            placements: vec![
                placed(0.0, 0.0, 80.0, 10.0),
                placed(80.0, 0.0, 40.0, 10.0),
                placed(120.0, 0.0, 40.0, 10.0),
            ],
            intrinsic_widths: (60.0, 140.0),
            min_intrinsic_height: 10.0,
            dry_baseline: None,
        },
    ];
    for case in cases {
        let name = case.name;
        let count = case.cells.len();
        let mut run = frame(
            over(box_node(Mounted::new(case.table)), case.cells),
            case.constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), case.size);
        mismatches.check(name, "cells", placements(&run, count), case.placements);
        let root = run.root();
        mismatches.check(
            name,
            "intrinsic widths",
            (
                run.min_intrinsic_width(root, INF),
                run.max_intrinsic_width(root, INF),
            ),
            case.intrinsic_widths,
        );
        mismatches.check(
            name,
            "dry layout",
            run.dry_layout(root, case.constraints),
            case.size,
        );
        mismatches.check(
            name,
            "minimum intrinsic height",
            run.min_intrinsic_height(root, case.constraints.max_width),
            case.min_intrinsic_height,
        );
        mismatches.check(
            name,
            "dry baseline",
            run.dry_baseline(root, case.constraints, TextBaseline::Alphabetic),
            case.dry_baseline,
        );
    }
    mismatches.assert_none("table shrink and rows");
}

/// `RenderTable.performLayout`'s vertical placement in one row of three
/// 50-wide columns whose middle cell is 40 tall and top-aligned: `top` at
/// the row top, `middle` at `(rowHeight − h)/2`, `bottom` at
/// `rowHeight − h`, `fill` laid out tight to the row height. A cell without
/// its own alignment takes the table's default.
pub(super) fn harness_table_aligns_cells_vertically_in_their_row() {
    let mut mismatches = Mismatches::default();
    let cases: [(
        &str,
        Option<TableCellVerticalAlignment>,
        TableCellVerticalAlignment,
        (Offset, Size),
    ); 5] = [
        (
            "top",
            Some(TableCellVerticalAlignment::Top),
            TableCellVerticalAlignment::Bottom,
            placed(0.0, 0.0, 50.0, 10.0),
        ),
        (
            // (40 − 10)/2
            "middle",
            Some(TableCellVerticalAlignment::Middle),
            TableCellVerticalAlignment::Top,
            placed(0.0, 15.0, 50.0, 10.0),
        ),
        (
            // 40 − 10
            "bottom",
            Some(TableCellVerticalAlignment::Bottom),
            TableCellVerticalAlignment::Top,
            placed(0.0, 30.0, 50.0, 10.0),
        ),
        (
            "fill",
            Some(TableCellVerticalAlignment::Fill),
            TableCellVerticalAlignment::Top,
            placed(0.0, 0.0, 50.0, 40.0),
        ),
        (
            // no alignment of its own: the default, bottom
            "the table's default",
            None,
            TableCellVerticalAlignment::Bottom,
            placed(0.0, 30.0, 50.0, 10.0),
        ),
    ];
    for (name, own, default, expected) in cases {
        let cell = match own {
            Some(alignment) => leaf(50.0, 10.0)
                .with_table_parent_data(TableCellParentData::new().with_alignment(alignment)),
            None => leaf(50.0, 10.0),
        };
        let run = frame(
            over(
                box_node(Mounted::new(
                    RenderTable::new(vec![TrackSize::Fixed(50.0); 2])
                        .with_vertical_alignment(default),
                )),
                vec![
                    cell,
                    leaf(50.0, 40.0).with_table_parent_data(
                        TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Top),
                    ),
                ],
            ),
            BoxConstraints::new(0.0, 300.0, 0.0, INF),
        );
        mismatches.check(
            name,
            "box size",
            run.box_geometry(run.root()),
            Size::new(100.0, 40.0),
        );
        mismatches.check(name, "cell", placements(&run, 1)[0], expected);
    }
    mismatches.assert_none("table vertical alignment");
}

/// `RenderTable.performLayout` for `baseline` cells: the row's
/// `beforeBaseline` is the largest baseline, its `afterBaseline` the largest
/// `height − baseline`, and the row is at least `before + after` tall; a
/// baseline cell sits at `before − its baseline`. One with no baseline stands on that line with its
/// bottom edge, where Flutter puts its top there and so draws it past the row (CSS 2.2 §17.5.3).
pub(super) fn harness_table_lines_baseline_cells_up_and_grows_the_row_below() {
    let mut mismatches = Mismatches::default();
    let baseline = |height, alphabetic| {
        box_node(SizedBaselineProbe {
            box_size: Size::new(50.0, height),
            alphabetic_offset: alphabetic,
        })
        .with_table_parent_data(
            TableCellParentData::new().with_alignment(TableCellVerticalAlignment::Baseline),
        )
    };
    let constraints = BoxConstraints::new(0.0, 300.0, 0.0, INF);
    let mut run = frame(
        over(
            box_node(Mounted::new(
                RenderTable::new(vec![TrackSize::Fixed(50.0); 3])
                    .with_text_baseline(Some(TextBaseline::Alphabetic)),
            )),
            vec![
                baseline(30.0, Some(20.0)),
                baseline(20.0, Some(5.0)),
                baseline(10.0, None),
                baseline(40.0, None),
                baseline(20.0, Some(5.0)),
                baseline(20.0, Some(20.0)),
            ],
        ),
        constraints,
    );
    let case = "baseline row";
    // before = max(20, 5) = 20; after = max(30 − 20, 20 − 5) = 15;
    // row = 20 + 15 = 35; the cell with no baseline counts its 10 for before and
    // sits at 20 − 10. In the second row it is the tallest: before = 40, row = 55
    mismatches.check(
        case,
        "box size",
        run.box_geometry(run.root()),
        Size::new(150.0, 90.0),
    );
    mismatches.check(
        case,
        "cells",
        placements(&run, 6),
        vec![
            placed(0.0, 0.0, 50.0, 30.0),
            placed(50.0, 15.0, 50.0, 20.0),
            placed(100.0, 10.0, 50.0, 10.0),
            placed(0.0, 35.0, 50.0, 40.0),
            placed(50.0, 70.0, 50.0, 20.0),
            placed(100.0, 55.0, 50.0, 20.0),
        ],
    );
    // the dry layout of the row lines the dry baselines up the same way
    let root = run.root();
    mismatches.check(
        case,
        "dry layout",
        run.dry_layout(root, constraints),
        Size::new(150.0, 90.0),
    );
    // With no text baseline to line up on, a baseline cell stands at the top of its row.
    let run = frame(
        over(
            box_node(Mounted::new(
                RenderTable::new(vec![TrackSize::Fixed(50.0); 2]).with_text_baseline(None),
            )),
            vec![baseline(30.0, Some(20.0)), baseline(20.0, Some(5.0))],
        ),
        constraints,
    );
    mismatches.check(
        "no text baseline",
        "cells",
        placements(&run, 2),
        vec![placed(0.0, 0.0, 50.0, 30.0), placed(50.0, 0.0, 50.0, 20.0)],
    );
    mismatches.assert_none("table baseline row");
}

// ============================================================================
// RenderOverflowBar
// ============================================================================

/// `RenderOverflowBar.performLayout`'s column, for the combinations of
/// direction, alignment and reading direction its family file does not
/// show: children `a` (30×20), `b` (40×10) and `c` (20×30) do not fit a row
/// 50 wide (90 > 50), so they stack 5 apart (`overflowSpacing`), from the top
/// in child order for `down` and from the last child for `up`. Across the
/// width 50: `start` is `0` (left to right) or `50 − w` (right to left),
/// `end` the reverse, `center` `(50 − w)/2`. The bar is
/// `constrain(50, Σ heights + 2·5) = (50, 70)`.
pub(super) fn harness_overflow_bar_places_its_column_for_each_alignment_and_direction() {
    let mut mismatches = Mismatches::default();
    let widths = [30.0, 40.0, 20.0];
    // y of a, b, c: down 0, 25, 40; up 50, 35, 0 (stacked c, b, a from the top)
    let down = [0.0, 25.0, 40.0];
    let up = [50.0, 35.0, 0.0];
    let start_ltr = [0.0, 0.0, 0.0];
    let end_ltr = widths.map(|w| 50.0 - w);
    let center = widths.map(|w| (50.0 - w) / 2.0);
    let cases: [(
        &str,
        VerticalDirection,
        OverflowBarAlignment,
        TextDirection,
        [f64; 3],
        [f64; 3],
    ); 12] = [
        (
            "down start ltr",
            VerticalDirection::Down,
            OverflowBarAlignment::Start,
            TextDirection::Ltr,
            start_ltr,
            down,
        ),
        (
            "down end ltr",
            VerticalDirection::Down,
            OverflowBarAlignment::End,
            TextDirection::Ltr,
            end_ltr,
            down,
        ),
        (
            "down center ltr",
            VerticalDirection::Down,
            OverflowBarAlignment::Center,
            TextDirection::Ltr,
            center,
            down,
        ),
        (
            "down start rtl",
            VerticalDirection::Down,
            OverflowBarAlignment::Start,
            TextDirection::Rtl,
            end_ltr,
            down,
        ),
        (
            "down end rtl",
            VerticalDirection::Down,
            OverflowBarAlignment::End,
            TextDirection::Rtl,
            start_ltr,
            down,
        ),
        (
            "down center rtl",
            VerticalDirection::Down,
            OverflowBarAlignment::Center,
            TextDirection::Rtl,
            center,
            down,
        ),
        (
            "up start ltr",
            VerticalDirection::Up,
            OverflowBarAlignment::Start,
            TextDirection::Ltr,
            start_ltr,
            up,
        ),
        (
            "up end ltr",
            VerticalDirection::Up,
            OverflowBarAlignment::End,
            TextDirection::Ltr,
            end_ltr,
            up,
        ),
        (
            "up center ltr",
            VerticalDirection::Up,
            OverflowBarAlignment::Center,
            TextDirection::Ltr,
            center,
            up,
        ),
        (
            "up start rtl",
            VerticalDirection::Up,
            OverflowBarAlignment::Start,
            TextDirection::Rtl,
            end_ltr,
            up,
        ),
        (
            "up end rtl",
            VerticalDirection::Up,
            OverflowBarAlignment::End,
            TextDirection::Rtl,
            start_ltr,
            up,
        ),
        (
            "up center rtl",
            VerticalDirection::Up,
            OverflowBarAlignment::Center,
            TextDirection::Rtl,
            center,
            up,
        ),
    ];
    for (name, direction, alignment, text_direction, xs, ys) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(
                    RenderOverflowBar::new()
                        .with_spacing(8.0)
                        .with_overflow_spacing(5.0)
                        .with_overflow_direction(direction)
                        .with_overflow_alignment(alignment)
                        .with_text_direction(text_direction),
                )),
                vec![leaf(30.0, 20.0), leaf(40.0, 10.0), leaf(20.0, 30.0)],
            ),
            BoxConstraints::new(0.0, 50.0, 0.0, 200.0),
        );
        mismatches.check(
            name,
            "box size",
            run.box_geometry(run.root()),
            Size::new(50.0, 70.0),
        );
        mismatches.check(
            name,
            "children",
            placements(&run, 3),
            vec![
                placed(xs[0], ys[0], 30.0, 20.0),
                placed(xs[1], ys[1], 40.0, 10.0),
                placed(xs[2], ys[2], 20.0, 30.0),
            ],
        );
    }
    mismatches.assert_none("overflow bar column");
}

// ============================================================================
// RenderIntrinsicWidth / RenderIntrinsicHeight
// ============================================================================

/// A leaf that reports intrinsic sizes of 45×25 but, laid out, takes
/// `constraints.biggest`: what it ends up as is what its parent forced.
#[derive(Debug)]
struct ExpandingLeaf;

const EXPANDING_INTRINSIC: Size = Size::new(45.0, 25.0);

impl Inspect for ExpandingLeaf {
    fn kind(&self) -> &'static str {
        "ExpandingLeaf"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for ExpandingLeaf {
    type Arity = flui_foundation::Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(constraints.biggest())
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(EXPANDING_INTRINSIC.width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(EXPANDING_INTRINSIC.width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(EXPANDING_INTRINSIC.height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(EXPANDING_INTRINSIC.height)
    }
}

/// `RenderIntrinsicWidth._childConstraints`: a width that is not tight is
/// tightened to `applyStep(child.maxIntrinsicWidth(maxHeight), stepWidth)`;
/// with a `stepHeight` the height is tightened to
/// `applyStep(child.maxIntrinsicHeight(maxWidth), stepHeight)`, where
/// `applyStep(x, s) = ceil(x / s) · s` and `tighten` clamps to the incoming
/// range. The child's intrinsic size is 45×25 and it takes the biggest size
/// it is allowed; the box is `constrain(child)`.
pub(super) fn harness_intrinsic_width_steps_its_child_to_whole_steps() {
    let mut mismatches = Mismatches::default();
    let loose = BoxConstraints::new(0.0, 200.0, 0.0, 200.0);
    let cases: [(&str, Option<f64>, Option<f64>, BoxConstraints, Size); 7] = [
        // width forced to 45; the height stays loose, so the child takes 200
        ("no steps", None, None, loose, Size::new(45.0, 200.0)),
        // ceil(45/20)·20 = 60
        (
            "step width 20",
            Some(20.0),
            None,
            loose,
            Size::new(60.0, 200.0),
        ),
        // ceil(25/10)·10 = 30
        (
            "step height 10",
            None,
            Some(10.0),
            loose,
            Size::new(45.0, 30.0),
        ),
        // (60, ceil(25/20)·20 = 40)
        (
            "both steps 20",
            Some(20.0),
            Some(20.0),
            loose,
            Size::new(60.0, 40.0),
        ),
        // a tight width is kept, step or not
        (
            "tight width",
            Some(20.0),
            None,
            BoxConstraints::new(100.0, 100.0, 0.0, 200.0),
            Size::new(100.0, 200.0),
        ),
        // ceil(45/150)·150 = 150, clamped to the maximum 120
        (
            "step past the maximum",
            Some(150.0),
            None,
            BoxConstraints::new(0.0, 120.0, 0.0, 200.0),
            Size::new(120.0, 200.0),
        ),
        // 45 clamped up to the minimum 80
        (
            "minimum above the intrinsic width",
            None,
            None,
            BoxConstraints::new(80.0, 200.0, 0.0, 200.0),
            Size::new(80.0, 200.0),
        ),
    ];
    for (name, step_width, step_height, constraints, size) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderIntrinsicWidth::new(
                    step_width,
                    step_height,
                ))),
                vec![box_node(ExpandingLeaf)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], (Offset::ZERO, size));
    }
    mismatches.assert_none("intrinsic width steps");
}

/// `RenderIntrinsicHeight._childConstraints`: a height that is not tight is
/// tightened to `child.maxIntrinsicHeight(maxWidth)`, clamped to the
/// incoming range; the width range passes through. The child's intrinsic
/// size is 45×25 and it takes the biggest size it is allowed.
pub(super) fn harness_intrinsic_height_forces_its_child_to_its_intrinsic_height() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, BoxConstraints, Size); 4] = [
        // the height is forced to 25; the width range stays, so 200
        (
            "loose",
            BoxConstraints::new(0.0, 200.0, 0.0, 200.0),
            Size::new(200.0, 25.0),
        ),
        (
            "narrower maximum width",
            BoxConstraints::new(0.0, 150.0, 0.0, 200.0),
            Size::new(150.0, 25.0),
        ),
        // a tight height is kept
        (
            "tight height",
            BoxConstraints::new(0.0, 200.0, 60.0, 60.0),
            Size::new(200.0, 60.0),
        ),
        // 25 clamped up to the minimum 40
        (
            "minimum height",
            BoxConstraints::new(0.0, 200.0, 40.0, 200.0),
            Size::new(200.0, 40.0),
        ),
    ];
    for (name, constraints, size) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderIntrinsicHeight::new())),
                vec![box_node(ExpandingLeaf)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], (Offset::ZERO, size));
    }
    mismatches.assert_none("intrinsic height");
}

// ============================================================================
// RenderSizedOverflowBox / RenderConstrainedOverflowBox
// ============================================================================

/// `RenderSizedOverflowBox.performLayout`: the box is
/// `constraints.constrain(requestedSize)`, the child is laid out under the
/// incoming constraints, and it sits at `alignment.alongOffset(size −
/// child)`. Requested 60×40 over a 100×20 child under a loose 200: free
/// `(−40, 20)`.
pub(super) fn harness_sized_overflow_box_claims_its_size_and_aligns_an_overflowing_child() {
    let mut mismatches = Mismatches::default();
    for (name, alignment) in NINE_ALIGNMENTS {
        let run = frame(
            over(
                box_node(Mounted::new(RenderSizedOverflowBox::new(
                    alignment,
                    Size::new(60.0, 40.0),
                ))),
                vec![leaf(100.0, 20.0)],
            ),
            BoxConstraints::loose(Size::new(200.0, 200.0)),
        );
        mismatches.check(
            name,
            "box size",
            run.box_geometry(run.root()),
            Size::new(60.0, 40.0),
        );
        mismatches.check(
            name,
            "child",
            placements(&run, 1)[0],
            (
                along(alignment, Size::new(-40.0, 20.0)),
                Size::new(100.0, 20.0),
            ),
        );
    }
    // the requested size is constrained: 300×300 under a loose 200
    let run = frame(
        over(
            box_node(Mounted::new(RenderSizedOverflowBox::centered(300.0, 300.0))),
            vec![leaf(100.0, 20.0)],
        ),
        BoxConstraints::loose(Size::new(200.0, 200.0)),
    );
    mismatches.check(
        "requested past the maximum",
        "box size",
        run.box_geometry(run.root()),
        Size::new(200.0, 200.0),
    );
    // centred: ((200 − 100)/2, (200 − 20)/2)
    mismatches.check(
        "requested past the maximum",
        "child",
        placements(&run, 1)[0],
        placed(50.0, 90.0, 100.0, 20.0),
    );
    // a tight parent sizes the child too: both 80×80
    let run = frame(
        over(
            box_node(Mounted::new(RenderSizedOverflowBox::centered(60.0, 40.0))),
            vec![leaf(100.0, 20.0)],
        ),
        BoxConstraints::tight(Size::new(80.0, 80.0)),
    );
    mismatches.check(
        "tight",
        "box size",
        run.box_geometry(run.root()),
        Size::new(80.0, 80.0),
    );
    mismatches.check(
        "tight",
        "child",
        placements(&run, 1)[0],
        placed(0.0, 0.0, 80.0, 80.0),
    );
    mismatches.assert_none("sized overflow box");
}

/// `RenderConstrainedOverflowBox.performLayout`: the child is laid out under
/// the incoming constraints with each given override replacing its bound;
/// the box is `constraints.biggest` for `max` and `constraints.constrain(
/// child)` for `deferToChild`; the child sits at `alignment.alongOffset(size
/// − child)`. Incoming at most 100×100; the child is 150×30.
pub(super) fn harness_constrained_overflow_box_fits_and_aligns_for_each_fit() {
    let mut mismatches = Mismatches::default();
    let at_most_100 = BoxConstraints::new(0.0, 100.0, 0.0, 100.0);
    let cases: [(
        &str,
        OverflowBoxFit,
        Alignment,
        [Option<f64>; 4],
        Size,
        (Offset, Size),
    ); 8] = [
        (
            // child constrained to (100, 30); centred: (0, (100 − 30)/2)
            "max, no overrides",
            OverflowBoxFit::Max,
            Alignment::CENTER,
            [None; 4],
            Size::new(100.0, 100.0),
            placed(0.0, 35.0, 100.0, 30.0),
        ),
        (
            // max width 200 lets the child keep 150; free (−50, 70)
            "max, wider maximum, center",
            OverflowBoxFit::Max,
            Alignment::CENTER,
            [None, Some(200.0), None, None],
            Size::new(100.0, 100.0),
            placed(-25.0, 35.0, 150.0, 30.0),
        ),
        (
            "max, wider maximum, top left",
            OverflowBoxFit::Max,
            Alignment::TOP_LEFT,
            [None, Some(200.0), None, None],
            Size::new(100.0, 100.0),
            placed(0.0, 0.0, 150.0, 30.0),
        ),
        (
            "max, wider maximum, bottom right",
            OverflowBoxFit::Max,
            Alignment::BOTTOM_RIGHT,
            [None, Some(200.0), None, None],
            Size::new(100.0, 100.0),
            placed(-50.0, 70.0, 150.0, 30.0),
        ),
        (
            // the box is constrain(150, 30) = (100, 30); free (−50, 0)
            "defer to child, wider maximum, center",
            OverflowBoxFit::DeferToChild,
            Alignment::CENTER,
            [None, Some(200.0), None, None],
            Size::new(100.0, 30.0),
            placed(-25.0, 0.0, 150.0, 30.0),
        ),
        (
            // min height 60: the child is (100, 60), the box the same
            "defer to child, taller minimum",
            OverflowBoxFit::DeferToChild,
            Alignment::BOTTOM_RIGHT,
            [None, None, Some(60.0), None],
            Size::new(100.0, 60.0),
            placed(0.0, 0.0, 100.0, 60.0),
        ),
        (
            // max height 10: the child is (100, 10); the box (100, 10)
            // under defer-to-child; the minimum 0 stays
            "defer to child, shorter maximum",
            OverflowBoxFit::DeferToChild,
            Alignment::CENTER,
            [None, None, None, Some(10.0)],
            Size::new(100.0, 10.0),
            placed(0.0, 0.0, 100.0, 10.0),
        ),
        (
            // min width 160 above the child's 150: the child is (160, 30);
            // centred in the full box: ((100 − 160)/2, (100 − 30)/2)
            "max, wider minimum",
            OverflowBoxFit::Max,
            Alignment::CENTER,
            [Some(160.0), Some(200.0), None, None],
            Size::new(100.0, 100.0),
            placed(-30.0, 35.0, 160.0, 30.0),
        ),
    ];
    for (name, fit, alignment, [min_width, max_width, min_height, max_height], size, child) in cases
    {
        let run = frame(
            over(
                box_node(Mounted::new(RenderConstrainedOverflowBox::new(
                    alignment, min_width, max_width, min_height, max_height, fit,
                ))),
                vec![leaf(150.0, 30.0)],
            ),
            at_most_100,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], child);
    }
    mismatches.assert_none("constrained overflow box");
}

// ============================================================================
// RenderBaseline
// ============================================================================

/// `RenderBaseline.performLayout`: the child is laid out under the loosened
/// constraints and moved to `top = baselineOffset − child baseline`, where a
/// child with no baseline of that kind counts its height; the box is
/// `constraints.constrain(child width, top + child height)`. The child is
/// 40×30 with its alphabetic baseline at 20.
pub(super) fn harness_baseline_moves_its_child_baseline_to_the_offset() {
    let mut mismatches = Mismatches::default();
    let loose = BoxConstraints::loose(Size::new(200.0, 200.0));
    let cases: [(
        &str,
        TextBaseline,
        f64,
        Option<f64>,
        BoxConstraints,
        Size,
        f64,
    ); 6] = [
        // top = 50 − 20 = 30; height 30 + 30
        (
            "below",
            TextBaseline::Alphabetic,
            50.0,
            Some(20.0),
            loose,
            Size::new(40.0, 60.0),
            30.0,
        ),
        // top = 10 − 20 = −10; height −10 + 30
        (
            "above",
            TextBaseline::Alphabetic,
            10.0,
            Some(20.0),
            loose,
            Size::new(40.0, 20.0),
            -10.0,
        ),
        // no ideographic baseline: the height 30 counts; top = 50 − 30
        (
            "other kind",
            TextBaseline::Ideographic,
            50.0,
            Some(20.0),
            loose,
            Size::new(40.0, 50.0),
            20.0,
        ),
        // no baseline at all: top = 50 − 30
        (
            "no baseline",
            TextBaseline::Alphabetic,
            50.0,
            None,
            loose,
            Size::new(40.0, 50.0),
            20.0,
        ),
        // the child is laid out loose (40×30) and the box constrained to
        // the tight 100×100; the child still sits at 30
        (
            "tight",
            TextBaseline::Alphabetic,
            50.0,
            Some(20.0),
            BoxConstraints::tight(Size::new(100.0, 100.0)),
            Size::new(100.0, 100.0),
            30.0,
        ),
        // top = 0 − 20; height −20 + 30
        (
            "zero offset",
            TextBaseline::Alphabetic,
            0.0,
            Some(20.0),
            loose,
            Size::new(40.0, 10.0),
            -20.0,
        ),
    ];
    for (name, kind, offset, alphabetic, constraints, size, top) in cases {
        let run = frame(
            over(
                box_node(Mounted::new(RenderBaseline::new(kind, offset))),
                vec![box_node(SizedBaselineProbe {
                    box_size: Size::new(40.0, 30.0),
                    alphabetic_offset: alphabetic,
                })],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(
            name,
            "child",
            placements(&run, 1)[0],
            placed(0.0, top, 40.0, 30.0),
        );
    }
    mismatches.assert_none("baseline offsets");
}

// ============================================================================
// RenderCustomSingleChildLayoutBox / RenderCustomMultiChildLayoutBox
// ============================================================================

/// A delegate whose answers are made of its inputs: it asks for half the
/// maximum width and 90 tall, lets the child have a quarter of each maximum,
/// and puts the child against the right edge, centred down.
#[derive(Debug)]
struct RightCenterDelegate;

impl SingleChildLayoutDelegate for RightCenterDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        Size::new(constraints.max_width / 2.0, 90.0)
    }

    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::new(
            0.0,
            constraints.max_width / 4.0,
            0.0,
            constraints.max_height / 4.0,
        )
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        Offset::new(
            size.width - child_size.width,
            (size.height - child_size.height) / 2.0,
        )
    }

    fn should_relayout(&self, _old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        false
    }
}

/// `RenderCustomSingleChildLayoutBox.performLayout`: the box is
/// `constraints.constrain(delegate.getSize(c))`, the child is laid out under
/// `delegate.getConstraintsForChild(c)`, and it sits at
/// `delegate.getPositionForChild(size, child.size)`, with the constrained
/// size and the child's actual one. The child is 40×40.
pub(super) fn harness_custom_single_child_layout_feeds_its_delegate_what_it_measured() {
    let mut mismatches = Mismatches::default();
    let cases: [(&str, BoxConstraints, Size, (Offset, Size)); 3] = [
        (
            // size (100, 90); the child at most (50, 50) keeps 40×40;
            // at (100 − 40, (90 − 40)/2)
            "loose 200",
            BoxConstraints::loose(Size::new(200.0, 200.0)),
            Size::new(100.0, 90.0),
            placed(60.0, 25.0, 40.0, 40.0),
        ),
        (
            // size (60, 90); the child at most (30, 30); at (30, 30)
            "loose 120",
            BoxConstraints::loose(Size::new(120.0, 120.0)),
            Size::new(60.0, 90.0),
            placed(30.0, 30.0, 30.0, 30.0),
        ),
        (
            // the asked (40, 90) is constrained to (80, 60); the child at
            // most (20, 15); at (80 − 20, (60 − 15)/2)
            "tight 80×60",
            BoxConstraints::tight(Size::new(80.0, 60.0)),
            Size::new(80.0, 60.0),
            placed(60.0, 22.5, 20.0, 15.0),
        ),
    ];
    for (name, constraints, size, child) in cases {
        let run = frame(
            over(
                box_node(RenderCustomSingleChildLayoutBox::new(Rc::new(
                    RightCenterDelegate,
                ))),
                vec![leaf(40.0, 40.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child", placements(&run, 1)[0], child);
    }
    mismatches.assert_none("custom single child layout");
}

/// A delegate that stacks children by id: `header` tight to the width at
/// its own height, `footer` (when present) loose at the bottom, and `body`
/// half the width, centred, in the height left between them.
#[derive(Debug)]
struct HeaderBodyFooterDelegate;

impl MultiChildLayoutDelegate for HeaderBodyFooterDelegate {
    fn perform_layout(
        &self,
        context: &mut dyn MultiChildLayoutContext,
        size: Size,
    ) -> flui_rendering::RenderResult<()> {
        let header = context.layout_child(
            "header",
            BoxConstraints::new(size.width, size.width, 0.0, size.height),
        )?;
        context.position_child("header", Offset::ZERO);
        let footer_height = if context.has_child("footer") {
            let footer = context.layout_child("footer", BoxConstraints::loose(size))?;
            context.position_child("footer", Offset::new(0.0, size.height - footer.height));
            footer.height
        } else {
            0.0
        };
        context.layout_child(
            "body",
            BoxConstraints::tight(Size::new(
                size.width / 2.0,
                size.height - header.height - footer_height,
            )),
        )?;
        context.position_child("body", Offset::new(size.width / 4.0, header.height));
        Ok(())
    }

    fn size(&self, constraints: BoxConstraints) -> Size {
        Size::new(constraints.max_width, 500.0)
    }

    fn should_relayout(&self, _old_delegate: &dyn MultiChildLayoutDelegate) -> bool {
        false
    }
}

fn with_layout_id(node: TreeNode, id: &str) -> TreeNode {
    node.with_multi_child_layout_parent_data(
        MultiChildLayoutParentData::zero().with_id(id.to_owned()),
    )
}

/// A layout whose children carry the ids of the last one asks the heap for nothing, and one whose
/// children traded their ids places each where its new id belongs.
pub(super) fn harness_custom_multi_child_layout_keeps_its_ids_between_layouts() {
    let meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
    let spent = Rc::clone(&meter.layout);
    let toolbar = over(
        box_node(RenderCustomMultiChildLayoutBox::new(Rc::new(
            HeaderBodyFooterDelegate,
        )))
        .label("toolbar"),
        vec![
            with_layout_id(leaf(10.0, 10.0), "body"),
            with_layout_id(leaf(10.0, 30.0), "footer"),
            with_layout_id(leaf(10.0, 20.0), "header"),
        ],
    );
    let mut run = RenderTester::mount(box_node(meter).label("meter").child(toolbar))
        .with_constraints(BoxConstraints::tight(Size::new(200.0, 100.0)))
        .run_mount();
    run.relayout();
    for label in ["toolbar", "meter"] {
        let id = run.id(label);
        run.owner_mut().mark_needs_layout(id);
    }
    run.relayout();
    let warm = spent.get();
    assert_eq!((warm.allocations, warm.reallocations), (0, 0));

    for (label, id) in [("c1", "header"), ("c2", "footer")] {
        let child = run.id(label);
        let _ = run.owner_mut().update_parent_data(child, |slot| {
            slot.set(Box::new(MultiChildLayoutParentData::zero().with_id(id)));
            flui_rendering::RenderUpdateImpact::LAYOUT
        });
    }
    run.relayout();
    let placed_at = |label| {
        let id = run.id(label);
        (run.offset(id), run.box_geometry(id))
    };
    // header (200, 30) at 0; footer (10, 20) at 100 − 20; body (100, 100 − 30 − 20) at (50, 30)
    assert_eq!(placed_at("c0"), placed(50.0, 30.0, 100.0, 50.0));
    assert_eq!(placed_at("c1"), placed(0.0, 0.0, 200.0, 30.0));
    assert_eq!(placed_at("c2"), placed(0.0, 80.0, 10.0, 20.0));

    // A child takes the place of the header.
    let toolbar = run.id("toolbar");
    let header = run.id("c1");
    let _ = run.owner_mut().remove_render_object(header);
    let fresh = run
        .owner_mut()
        .insert_child_render_object::<flui_rendering::protocol::BoxProtocol>(
            toolbar,
            Box::new(RenderColoredBox::red(10.0, 40.0)),
        )
        .expect("the toolbar is in the tree");

    let _ = run.owner_mut().update_parent_data(fresh, |slot| {
        slot.set(Box::new(
            MultiChildLayoutParentData::zero().with_id("header"),
        ));
        flui_rendering::RenderUpdateImpact::LAYOUT
    });
    run.relayout();
    assert_eq!(run.box_geometry(fresh), Size::new(200.0, 40.0));

    // One child fewer than the last layout had.
    let footer = run.id("c2");
    let _ = run.owner_mut().remove_render_object(footer);
    run.relayout();
    let body = run.id("c0");
    assert_eq!(
        (run.offset(body), run.box_geometry(body)),
        placed(50.0, 40.0, 100.0, 60.0)
    );
}

/// Two children of one id, and a child its delegate forgot, fail the layout.
pub(super) fn harness_custom_multi_child_layout_refuses_a_repeated_and_a_forgotten_id() {
    for extra in ["header", "aside"] {
        let toolbar = over(
            box_node(RenderCustomMultiChildLayoutBox::new(Rc::new(
                HeaderBodyFooterDelegate,
            ))),
            vec![
                with_layout_id(leaf(10.0, 10.0), "body"),
                with_layout_id(leaf(10.0, 20.0), "header"),
                with_layout_id(leaf(10.0, 30.0), extra),
            ],
        );
        let failed = RenderTester::mount(toolbar)
            .with_constraints(BoxConstraints::tight(Size::new(200.0, 100.0)))
            .try_run_layout()
            .expect_err("the layout is refused");
        assert!(
            matches!(failed, flui_rendering::RenderError::Poisoned { .. }),
            "{extra}: {failed}"
        );
    }
}

/// `RenderCustomMultiChildLayoutBox.performLayout`: the box is
/// `constraints.constrain(delegate.getSize(c))`, and the delegate's
/// `performLayout` sees that size and reaches each child by its layout id,
/// whatever its position among the children; `hasChild` answers for an id
/// no child carries. The children are mounted body, footer, header.
pub(super) fn harness_custom_multi_child_layout_reaches_children_by_id_in_any_order() {
    let mut mismatches = Mismatches::default();
    let tight = BoxConstraints::tight(Size::new(200.0, 100.0));
    // header (200, 20) at 0; footer (10, 30) at 100 − 30;
    // body (100, 100 − 20 − 30) at (200/4, 20)
    let run = frame(
        over(
            box_node(RenderCustomMultiChildLayoutBox::new(Rc::new(
                HeaderBodyFooterDelegate,
            ))),
            vec![
                with_layout_id(leaf(10.0, 10.0), "body"),
                with_layout_id(leaf(10.0, 30.0), "footer"),
                with_layout_id(leaf(10.0, 20.0), "header"),
            ],
        ),
        tight,
    );
    let case = "with a footer";
    mismatches.check(
        case,
        "box size",
        run.box_geometry(run.root()),
        Size::new(200.0, 100.0),
    );
    mismatches.check(
        case,
        "children",
        placements(&run, 3),
        vec![
            placed(50.0, 20.0, 100.0, 50.0),
            placed(0.0, 70.0, 10.0, 30.0),
            placed(0.0, 0.0, 200.0, 20.0),
        ],
    );
    // no footer: body (100, 150 − 20) at (50, 20); the asked height 500 is
    // constrained to a loose 150
    let run = frame(
        over(
            box_node(RenderCustomMultiChildLayoutBox::new(Rc::new(
                HeaderBodyFooterDelegate,
            ))),
            vec![
                with_layout_id(leaf(10.0, 10.0), "body"),
                with_layout_id(leaf(10.0, 20.0), "header"),
            ],
        ),
        BoxConstraints::loose(Size::new(200.0, 150.0)),
    );
    let case = "without a footer";
    mismatches.check(
        case,
        "box size",
        run.box_geometry(run.root()),
        Size::new(200.0, 150.0),
    );
    mismatches.check(
        case,
        "children",
        placements(&run, 2),
        vec![
            placed(50.0, 20.0, 100.0, 130.0),
            placed(0.0, 0.0, 200.0, 20.0),
        ],
    );
    mismatches.assert_none("custom multi child layout");
}
