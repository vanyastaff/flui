//! Rows of layout geometry: each table mounts one layout render object over
//! fixed-size leaves and asserts every child's offset and size, and the box's
//! own size, for each value of each option the object takes.
//!
//! The expected numbers follow Flutter 3.50.1's algorithm for the same render
//! object (`RenderPositionedBox`, `RenderFlex`, `RenderStack`, `RenderWrap`,
//! `RenderFittedBox` with `applyBoxFit`, …), and each case's comment gives the
//! formula it comes from. A table collects every mismatching case before it
//! fails, so one broken option does not hide the others.

#![expect(
    clippy::type_complexity,
    reason = "a table's row type is its columns, written once over the array it types"
)]

use std::fmt::Debug;

use super::SizedBaselineProbe;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, EdgeInsets, Offset, Size};
use flui_objects::{
    AspectRatioFactor, CrossAxisAlignment, FractionFactor, MainAxisAlignment, MainAxisSize,
    RenderAlign, RenderAspectRatio, RenderColoredBox, RenderConstrainedBox,
    RenderConstraintsTransformBox, RenderFittedBox, RenderFlex, RenderFractionalTranslation,
    RenderFractionallySizedBox, RenderIndexedStack, RenderLimitedBox, RenderPadding,
    RenderRotatedBox, RenderStack, RenderTransform, RenderWrap, StackFit, TranslationFraction,
    VerticalDirection, WrapAlignment, WrapCrossAlignment,
};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::parent_data::{FlexFit, FlexParentData, StackParentData};
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::TextBaseline;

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

const LABELS: [&str; 5] = ["c0", "c1", "c2", "c3", "c4"];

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
                box_node(RenderAlign::new(alignment)),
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
        let run = frame(over(box_node(align), vec![leaf(40.0, 20.0)]), constraints);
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
                let row = RenderFlex::row()
                    .with_main_axis_alignment(alignment)
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_spacing(spacing)
                    .with_text_direction(if reversed {
                        TextDirection::Rtl
                    } else {
                        TextDirection::Ltr
                    });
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

                let column = RenderFlex::column()
                    .with_main_axis_alignment(alignment)
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_spacing(spacing)
                    .with_vertical_direction(if reversed {
                        VerticalDirection::Up
                    } else {
                        VerticalDirection::Down
                    });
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
        let row = RenderFlex::row()
            .with_cross_axis_alignment(cross)
            .with_vertical_direction(vertical);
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
        let column = RenderFlex::column()
            .with_cross_axis_alignment(cross)
            .with_text_direction(direction);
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
    let row = RenderFlex::row()
        .with_main_axis_size(MainAxisSize::Min)
        .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
        .with_text_baseline(TextBaseline::Alphabetic);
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
                box_node(flex),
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
        let run = frame(over(box_node(flex), flex_children(&children)), constraints);
        mismatches.check(name, "children", placements(&run, 3), expected);
    }
    mismatches.assert_none("flex factors");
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
            box_node(RenderStack::new().with_alignment(alignment)),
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
            box_node(
                RenderIndexedStack::new()
                    .with_index(Some(0))
                    .with_alignment(alignment),
            ),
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
                box_node(RenderStack::new().with_fit(fit)),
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
                box_node(RenderIndexedStack::new().with_index(Some(0)).with_fit(fit)),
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
                box_node(RenderStack::new().with_alignment(alignment)),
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
        over(box_node(wrap), children),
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
                    box_node(RenderFittedBox::new(fit, Alignment::CENTER, Clip::None)),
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
                box_node(RenderFittedBox::new(fit, alignment, Clip::None)),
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
        let run = frame(over(box_node(render), vec![leaf(30.0, 30.0)]), constraints);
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
                box_node(RenderRotatedBox::new(turns)),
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
        over(box_node(RenderRotatedBox::new(1)), vec![leaf(60.0, 100.0)]),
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
                box_node(RenderConstraintsTransformBox::new(
                    alignment,
                    axis,
                    Clip::None,
                )),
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
                box_node(RenderConstrainedBox::new(additional)),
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
            over(box_node(limited), vec![leaf(width, height)]),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "child size", run.box_geometry(run.id("c0")), size);
    }
    mismatches.assert_none("limited box");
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
        let run = frame(over(box_node(render), vec![leaf(10.0, 10.0)]), constraints);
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
        let run = frame(over(box_node(padding), vec![leaf(30.0, 30.0)]), constraints);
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
            box_node(RenderTransform::translate(50.0, 10.0)),
            (50.0, 10.0),
            (60.0, 20.0),
            (5.0, 5.0),
        ),
        // scale ×2 about the centre (20, 20): x' = 2·x − 20, so the child
        // spans (−20, −20)…(60, 60); (55, 55) is child (37.5, 37.5)
        (
            "scale about the centre",
            box_node(RenderTransform::uniform_scale(2.0)),
            (-20.0, -20.0),
            (55.0, 55.0),
            (75.0, 75.0),
        ),
        // fraction (0.5, 0.25) of 40×40: origin at (20, 10)
        (
            "fractional translation",
            box_node(RenderFractionalTranslation::translated(
                TranslationFraction::new(0.5, 0.25),
            )),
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
