//! Rows of layout geometry for the box layout objects the `layout_geometry`
//! family does not cover: each table mounts one render object over leaves of
//! known sizes and asserts every child's offset and size, and the box's own
//! size, for each value of each option the object takes.
//!
//! The expected numbers follow Flutter 3.50.1's algorithm for the same render
//! object (`RenderListBody`, `RenderFlow`, `RenderTable`, `RenderOverflowBar`,
//! `RenderIntrinsicWidth`, `RenderIntrinsicHeight`, `RenderSizedOverflowBox`,
//! `RenderConstrainedOverflowBox`, `RenderBaseline` and the custom layout
//! boxes), and each case's comment gives the formula it comes from. A table
//! collects every mismatching case before it fails, so one broken option does
//! not hide the others.

#![expect(
    clippy::type_complexity,
    reason = "a table's row type is its columns, written once over the array it types"
)]

use std::any::Any;
use std::collections::HashMap;
use std::fmt::Debug;
use std::rc::Rc;

use super::SizedBaselineProbe;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    OverflowBarAlignment, OverflowBoxFit, RenderBaseline, RenderColoredBox,
    RenderConstrainedOverflowBox, RenderCustomMultiChildLayoutBox,
    RenderCustomSingleChildLayoutBox, RenderFlow, RenderIntrinsicHeight, RenderIntrinsicWidth,
    RenderListBody, RenderOverflowBar, RenderSizedOverflowBox, RenderTable, TableColumnWidth,
    VerticalDirection,
};
use flui_painting::Alignment;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::context::{BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext};
use flui_rendering::delegates::{
    FlowDelegate, FlowPaintingContext, MultiChildLayoutContext, MultiChildLayoutDelegate,
    SingleChildLayoutDelegate,
};
use flui_rendering::parent_data::{
    BoxParentData, MultiChildLayoutParentData, TableCellParentData, TableCellVerticalAlignment,
};
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};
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

    /// Compares a point a 4×4 float matrix produced.
    fn check_point(&mut self, case: &str, what: &str, actual: (f64, f64), expected: (f64, f64)) {
        if (actual.0 - expected.0).abs() > 1e-9 || (actual.1 - expected.1).abs() > 1e-9 {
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
// RenderListBody
// ============================================================================

/// `RenderListBody.performLayout`: each child is laid out tight to the cross
/// axis's maximum and unbounded along the main axis; the main extent is the
/// sum of the children's, and the box is `constraints.constrain(main, cross
/// max)`. A forward direction places child `i` at the sum of the extents
/// before it; a reversed one at `sum − (extents up to and including i)`,
/// measured from the sum, not from the constrained size.
pub(super) fn harness_list_body_stacks_its_children_along_each_direction() {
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
            // the box grows to the minimum height 100, and the reversed
            // children still count from the sum 60: y = 40, 30, 0
            "bottom to top under a minimum height",
            AxisDirection::BottomToTop,
            BoxConstraints::new(0.0, 100.0, 100.0, INF),
            Size::new(100.0, 100.0),
            [
                placed(0.0, 40.0, 100.0, 20.0),
                placed(0.0, 30.0, 100.0, 10.0),
                placed(0.0, 0.0, 100.0, 30.0),
            ],
        ),
    ];
    for (name, direction, constraints, size, expected) in cases {
        let run = frame(
            over(
                box_node(RenderListBody::with_axis_direction(direction)),
                vec![leaf(30.0, 20.0), leaf(50.0, 10.0), leaf(40.0, 30.0)],
            ),
            constraints,
        );
        mismatches.check(name, "box size", run.box_geometry(run.root()), size);
        mismatches.check(name, "children", placements(&run, 3), expected.to_vec());
    }
    mismatches.assert_none("list body directions");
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

fn column_widths(widths: [TableColumnWidth; 3]) -> HashMap<usize, TableColumnWidth> {
    widths.into_iter().enumerate().collect()
}

/// `RenderTable._computeColumnWidths`, one row of three cells whose intrinsic
/// widths are 30, 50 and 20 (heights 10, 20, 15): each column starts at its
/// maximum intrinsic width (a flex column's is 0, a fraction's is
/// `fraction · max width`); with flex columns and `tableWidth < maxWidth`
/// each flex column grows to `(maxWidth − unflexed) · flex / totalFlex`
/// unless it is already wider; with none and `tableWidth < minWidth` every
/// column grows by `(minWidth − tableWidth) / columns`; past the maximum the
/// flex columns shrink first, then every column above its minimum shrinks by
/// `deficit / availableColumns` in rounds. A cell is laid out at its column's
/// width, the row is as tall as its tallest cell, and the box is
/// `constrain(Σ widths, Σ rows)`. Right-to-left puts column 0 at the right.
pub(super) fn harness_table_resolves_each_column_width_kind() {
    let mut mismatches = Mismatches::default();
    let at_most_300 = BoxConstraints::new(0.0, 300.0, 0.0, INF);
    let cases: [(
        &str,
        [TableColumnWidth; 3],
        TextDirection,
        BoxConstraints,
        Size,
        [f64; 3],
        [f64; 3],
    ); 6] = [
        (
            // unflexed 60; remaining 300 − 60 = 240 split 1:2 → 80, 160
            "fixed and two flexes",
            [
                TableColumnWidth::Fixed(60.0),
                TableColumnWidth::Flex(1.0),
                TableColumnWidth::Flex(2.0),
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
                TableColumnWidth::Fixed(60.0),
                TableColumnWidth::Flex(1.0),
                TableColumnWidth::Flex(2.0),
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
                TableColumnWidth::Intrinsic { flex: None },
                TableColumnWidth::Fraction(0.25),
                TableColumnWidth::Flex(1.0),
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
                TableColumnWidth::Fixed(200.0),
                TableColumnWidth::Intrinsic { flex: Some(1.0) },
                TableColumnWidth::Intrinsic { flex: Some(1.0) },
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
                TableColumnWidth::Fixed(40.0),
                TableColumnWidth::Fixed(50.0),
                TableColumnWidth::Fixed(60.0),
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
                TableColumnWidth::max(
                    TableColumnWidth::Fixed(100.0),
                    TableColumnWidth::Fraction(0.25),
                ),
                TableColumnWidth::min(
                    TableColumnWidth::Fixed(100.0),
                    TableColumnWidth::Fraction(0.1),
                ),
                TableColumnWidth::Flex(1.0),
            ],
            TextDirection::Ltr,
            at_most_300,
            Size::new(300.0, 20.0),
            [0.0, 100.0, 130.0],
            [100.0, 30.0, 170.0],
        ),
    ];
    for (name, widths, direction, constraints, size, lefts, expected_widths) in cases {
        let run = frame(
            over(
                box_node(
                    RenderTable::new(3)
                        .with_column_widths(column_widths(widths))
                        .with_text_direction(direction),
                ),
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

/// `RenderTable._computeColumnWidths` past the maximum width with no flex:
/// `deficit = 280 − 190 = 90` over three available columns. Round one takes
/// 30 from each column above its minimum (120 → 90, 60 → 30; the fixed
/// column has no room) and leaves two columns; round two takes 15 (90 → 75)
/// and stops column 1 at its minimum 20 (deficit 15 − 10 = 5); round three
/// takes the last 5 from column 0 (75 → 70). Rows: two rows of three, each as
/// tall as its tallest cell, the second starting at the first's height.
pub(super) fn harness_table_shrinks_columns_to_their_minimums_and_stacks_rows() {
    let mut mismatches = Mismatches::default();
    let narrowable = |min_width, max_width, height| {
        box_node(NarrowableLeaf {
            min_width,
            max_width,
            height,
        })
    };
    let run = frame(
        over(
            box_node(RenderTable::new(3).with_column_widths(column_widths([
                TableColumnWidth::Intrinsic { flex: None },
                TableColumnWidth::Intrinsic { flex: None },
                TableColumnWidth::Fixed(100.0),
            ]))),
            vec![
                narrowable(40.0, 120.0, 10.0),
                narrowable(20.0, 60.0, 25.0),
                leaf(10.0, 5.0),
                leaf(10.0, 8.0),
                leaf(10.0, 30.0),
                leaf(10.0, 12.0),
            ],
        ),
        BoxConstraints::new(0.0, 190.0, 0.0, INF),
    );
    let case = "shrink past the maximum";
    // rows: max(10, 25, 5) = 25, max(8, 30, 12) = 30
    mismatches.check(
        case,
        "box size",
        run.box_geometry(run.root()),
        Size::new(190.0, 55.0),
    );
    mismatches.check(
        case,
        "cells",
        placements(&run, 6),
        vec![
            placed(0.0, 0.0, 70.0, 10.0),
            placed(70.0, 0.0, 20.0, 25.0),
            placed(90.0, 0.0, 100.0, 5.0),
            placed(0.0, 25.0, 70.0, 8.0),
            placed(70.0, 25.0, 20.0, 30.0),
            placed(90.0, 25.0, 100.0, 12.0),
        ],
    );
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
                .with_table_parent_data(TableCellParentData::zero().with_alignment(alignment)),
            None => leaf(50.0, 10.0),
        };
        let run = frame(
            over(
                box_node(
                    RenderTable::new(2)
                        .with_default_column_width(TableColumnWidth::Fixed(50.0))
                        .with_default_vertical_alignment(default),
                ),
                vec![
                    cell,
                    leaf(50.0, 40.0).with_table_parent_data(
                        TableCellParentData::zero().with_alignment(TableCellVerticalAlignment::Top),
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
/// baseline cell sits at `before − its baseline`, and one with no baseline,
/// whose entry in `baselines` stays 0, at `before`.
pub(super) fn harness_table_lines_baseline_cells_up_and_grows_the_row_below() {
    let mut mismatches = Mismatches::default();
    let baseline = |height, alphabetic| {
        box_node(SizedBaselineProbe {
            box_size: Size::new(50.0, height),
            alphabetic_offset: alphabetic,
        })
        .with_table_parent_data(
            TableCellParentData::zero().with_alignment(TableCellVerticalAlignment::Baseline),
        )
    };
    let run = frame(
        over(
            box_node(
                RenderTable::new(3)
                    .with_default_column_width(TableColumnWidth::Fixed(50.0))
                    .with_text_baseline(Some(TextBaseline::Alphabetic)),
            ),
            vec![
                baseline(30.0, Some(20.0)),
                baseline(20.0, Some(5.0)),
                baseline(10.0, None),
            ],
        ),
        BoxConstraints::new(0.0, 300.0, 0.0, INF),
    );
    let case = "baseline row";
    // before = max(20, 5) = 20; after = max(30 − 20, 20 − 5) = 15;
    // row = max(10, 20 + 15) = 35; the cell with no baseline counts 0 for
    // it and sits at 20 − 0
    mismatches.check(
        case,
        "box size",
        run.box_geometry(run.root()),
        Size::new(150.0, 35.0),
    );
    mismatches.check(
        case,
        "cells",
        placements(&run, 3),
        vec![
            placed(0.0, 0.0, 50.0, 30.0),
            placed(50.0, 15.0, 50.0, 20.0),
            placed(100.0, 20.0, 50.0, 10.0),
        ],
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
    // y of a, b, c: down 0, 25, 40; up (c, b, a) 50, 35, 0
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
                box_node(
                    RenderOverflowBar::new()
                        .with_spacing(8.0)
                        .with_overflow_spacing(5.0)
                        .with_overflow_direction(direction)
                        .with_overflow_alignment(alignment)
                        .with_text_direction(text_direction),
                ),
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
                box_node(RenderIntrinsicWidth::new(step_width, step_height)),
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
                box_node(RenderIntrinsicHeight::new()),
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
                box_node(RenderSizedOverflowBox::new(
                    alignment,
                    Size::new(60.0, 40.0),
                )),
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
            box_node(RenderSizedOverflowBox::centered(300.0, 300.0)),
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
            box_node(RenderSizedOverflowBox::centered(60.0, 40.0)),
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
    ); 7] = [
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
    ];
    for (name, fit, alignment, [min_width, max_width, min_height, max_height], size, child) in cases
    {
        let run = frame(
            over(
                box_node(RenderConstrainedOverflowBox::new(
                    alignment, min_width, max_width, min_height, max_height, fit,
                )),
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
                box_node(RenderBaseline::new(kind, offset)),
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
    // no footer: body (100, 100 − 20) at (50, 20); the asked height 500 is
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
