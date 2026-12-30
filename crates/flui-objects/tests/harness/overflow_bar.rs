//! Rows of `RenderOverflowBar` (`crates/flui-objects/src/layout/overflow_bar.rs`): its children
//! form a row while the row fits the maximum width and a column of the same children when it
//! does not; the dry layout takes the layout's form and the intrinsic heights decide it by the
//! children's intrinsic widths; the column runs from either end and places its children across
//! the width by its alignment; and a right-to-left bar is the left-to-right one mirrored.

use std::cell::Cell;
use std::rc::Rc;

use super::{RenderTestBox, SizedBaselineProbe};
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_foundation::{Leaf, TextDirection};
use flui_objects::{
    CrossAxisAlignment, MainAxisAlignment, OverflowBarAlignment, RenderAlign, RenderColoredBox,
    RenderFlex, RenderOverflowBar, VerticalDirection,
};
use flui_painting::Alignment;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext},
    parent_data::BoxParentData,
    testing::{BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, edit_render_object},
    traits::{RenderBox, TextBaseline},
};

/// The gap between two children of the row.
const SPACING: f64 = 10.0;
/// The gap between two children of the column.
const OVERFLOW_SPACING: f64 = 5.0;
/// The row of the three children `a` (30×20), `b` (40×10) and `c` (20×30): their widths and
/// two gaps.
const ROW_WIDTH: f64 = 110.0;
/// The children's sizes in child order.
const SIZES: [Size; 3] = [
    Size::new(30.0, 20.0),
    Size::new(40.0, 10.0),
    Size::new(20.0, 30.0),
];
const LABELS: [&str; 3] = ["a", "b", "c"];

/// `bar` over `a`, `b` and `c`, with [`SPACING`] and [`OVERFLOW_SPACING`].
fn bar(bar: RenderOverflowBar) -> TreeNode {
    over_three(
        bar.with_spacing(SPACING)
            .with_overflow_spacing(OVERFLOW_SPACING),
    )
}

/// `bar` over `a`, `b` and `c`, with the gaps `bar` has.
fn over_three(bar: RenderOverflowBar) -> TreeNode {
    box_node(bar)
        .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("a"))
        .child(box_node(RenderColoredBox::green(40.0, 10.0)).label("b"))
        .child(box_node(RenderColoredBox::blue(20.0, 30.0)).label("c"))
}

/// At most `width` wide and 200 tall.
fn up_to(width: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, 200.0)
}

/// `tree` laid out under `constraints`, with its dry layout checked against the layout.
fn lay_out(tree: TreeNode, constraints: BoxConstraints) -> FrameRun {
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints)
        .run_frame();
    let root = run.root();
    let size = run.box_geometry(root);
    assert_eq!(
        run.dry_layout(root, constraints),
        size,
        "the dry layout differs from the layout under {constraints:?}"
    );
    run
}

/// The offsets of `a`, `b` and `c`.
fn offsets(run: &FrameRun) -> [Offset; 3] {
    LABELS.map(|label| run.offset(run.id(label)))
}

fn assert_near(actual: [Offset; 3], expected: [Offset; 3], case: &str) {
    for ((actual, expected), label) in actual.iter().zip(expected).zip(LABELS) {
        assert!(
            (actual.dx - expected.dx).abs() < 1e-9 && (actual.dy - expected.dy).abs() < 1e-9,
            "{case}: `{label}` at {actual:?}, expected {expected:?}"
        );
    }
}

pub(super) fn harness_overflow_bar_wraps_to_a_column_when_its_row_does_not_fit() {
    // Room for the row: it is as wide as its children and their gaps, and centres each child
    // on the tallest.
    let run = lay_out(bar(RenderOverflowBar::new()), up_to(120.0));
    assert_eq!(run.box_geometry(run.root()), Size::new(ROW_WIDTH, 30.0));
    assert_eq!(
        offsets(&run),
        [
            Offset::new(0.0, 5.0),
            Offset::new(40.0, 10.0),
            Offset::new(90.0, 0.0)
        ]
    );
    assert_eq!(run.hit_first(95.0, 15.0), Some(run.id("c")));
    assert!(
        !run.hit(115.0, 15.0).contains(&run.root()),
        "the bar is hit beyond its own width"
    );

    // A row exactly as wide as the maximum still fits.
    let run = lay_out(bar(RenderOverflowBar::new()), up_to(ROW_WIDTH));
    assert_eq!(run.box_geometry(run.root()), Size::new(ROW_WIDTH, 30.0));
    assert_eq!(run.offset(run.id("c")), Offset::new(90.0, 0.0));

    // One pixel less: a column as wide as the maximum, its children and gaps tall.
    let run = lay_out(bar(RenderOverflowBar::new()), up_to(ROW_WIDTH - 1.0));
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(ROW_WIDTH - 1.0, 20.0 + 10.0 + 30.0 + 2.0 * OVERFLOW_SPACING)
    );
    assert_eq!(
        offsets(&run),
        [
            Offset::new(0.0, 0.0),
            Offset::new(0.0, 25.0),
            Offset::new(0.0, 40.0)
        ]
    );
    assert_eq!(run.hit_first(5.0, 30.0), Some(run.id("b")));

    // A column taller than the height it may take keeps its children where they are and is
    // hit only inside its own size.
    let run = lay_out(
        bar(RenderOverflowBar::new()),
        BoxConstraints::new(0.0, ROW_WIDTH - 1.0, 0.0, 50.0),
    );
    assert_eq!(
        run.box_geometry(run.root()),
        Size::new(ROW_WIDTH - 1.0, 50.0)
    );
    assert_eq!(run.offset(run.id("c")), Offset::new(0.0, 40.0));
    assert_eq!(run.hit_first(5.0, 45.0), Some(run.id("c")));
    assert!(
        run.hit(5.0, 60.0).is_empty(),
        "the part of `c` below the bar is hit"
    );

    // An aligned row takes the whole width it may.
    let run = lay_out(
        bar(RenderOverflowBar::new().with_alignment(Some(MainAxisAlignment::End))),
        up_to(120.0),
    );
    assert_eq!(run.box_geometry(run.root()), Size::new(120.0, 30.0));
    assert_eq!(run.offset(run.id("a")), Offset::new(10.0, 5.0));

    // ... which an unbounded width does not give: the row keeps its own width.
    let run = lay_out(
        bar(RenderOverflowBar::new().with_alignment(Some(MainAxisAlignment::Center))),
        BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY),
    );
    assert_eq!(run.box_geometry(run.root()), Size::new(ROW_WIDTH, 30.0));
    assert_eq!(run.offset(run.id("a")), Offset::new(0.0, 5.0));

    // A row a rounding error wider than the bar is still a row: 0.1 + 0.2 is
    // 0.30000000000000004. Its free width is that error below zero, which moves no child out of
    // the bar, whatever the alignment.
    for alignment in [
        None,
        Some(MainAxisAlignment::End),
        Some(MainAxisAlignment::Center),
        Some(MainAxisAlignment::SpaceBetween),
    ] {
        let run = lay_out(
            box_node(RenderOverflowBar::new().with_alignment(alignment))
                .child(box_node(RenderColoredBox::red(0.1, 10.0)).label("first"))
                .child(box_node(RenderColoredBox::green(0.2, 10.0)).label("second")),
            up_to(0.3),
        );
        assert_eq!(
            run.box_geometry(run.root()),
            Size::new(0.3, 10.0),
            "{alignment:?}"
        );
        let first = run.offset(run.id("first"));
        let second = run.offset(run.id("second"));
        assert_eq!(
            (first.dy, second.dy),
            (0.0, 0.0),
            "{alignment:?}: the children are not in one row"
        );
        assert!(
            first.dx.abs() < 1e-9 && (second.dx - 0.1).abs() < 1e-9,
            "{alignment:?}: the children at {first:?} and {second:?}"
        );
    }

    // A negative or non-finite gap is no gap, in the row and in the column alike, so no two
    // children overlap and no geometry is non-finite.
    for spacing in [-10.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let run = lay_out(
            over_three(RenderOverflowBar::new().with_spacing(spacing)),
            up_to(120.0),
        );
        assert_eq!(
            run.box_geometry(run.root()),
            Size::new(90.0, 30.0),
            "spacing {spacing}"
        );
        assert_eq!(
            offsets(&run).map(|offset| offset.dx),
            [0.0, 30.0, 70.0],
            "spacing {spacing}"
        );
        let run = lay_out(
            over_three(RenderOverflowBar::new().with_overflow_spacing(spacing)),
            up_to(80.0),
        );
        assert_eq!(
            run.box_geometry(run.root()),
            Size::new(80.0, 60.0),
            "overflow spacing {spacing}"
        );
        assert_eq!(
            offsets(&run).map(|offset| offset.dy),
            [0.0, 20.0, 30.0],
            "overflow spacing {spacing}"
        );
    }

    // No children: the smallest size, and no intrinsic extent.
    let mut run = lay_out(
        box_node(RenderOverflowBar::new().with_spacing(SPACING)),
        BoxConstraints::new(15.0, 120.0, 25.0, 200.0),
    );
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(15.0, 25.0));
    assert_eq!(run.min_intrinsic_width(root, f64::INFINITY), 0.0);
    assert_eq!(run.max_intrinsic_width(root, f64::INFINITY), 0.0);
    assert_eq!(run.min_intrinsic_height(root, 100.0), 0.0);
    assert_eq!(run.max_intrinsic_height(root, 100.0), 0.0);
}

/// The height of one line of a [`LineOfWords`].
const LINE: f64 = 10.0;

/// A leaf laid out as a line of `words` words, each `word` wide, broken where its width runs
/// out: it narrows to one word and grows a line of [`LINE`] each time it breaks, and its
/// intrinsics report those widths and heights. Its minimum intrinsic width is less than the
/// width it takes in a row, which a box of one fixed size cannot show.
#[derive(Debug, Clone, Copy)]
struct LineOfWords {
    word: f64,
    words: usize,
}

impl LineOfWords {
    /// Its size when it may be `width` wide.
    fn size_at(self, width: f64) -> Size {
        // A float cast saturates, so an unbounded width takes every word on one line.
        let per_line = ((width / self.word).floor() as usize).clamp(1, self.words);
        Size::new(
            per_line as f64 * self.word,
            self.words.div_ceil(per_line) as f64 * LINE,
        )
    }
}

impl Inspect for LineOfWords {
    fn kind(&self) -> &'static str {
        "LineOfWords"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for LineOfWords {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        let constraints = *ctx.constraints();
        Ok(constraints.constrain(self.size_at(constraints.max_width)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(self.size_at(constraints.max_width)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.word)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.word * self.words as f64)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size_at(width).height)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.size_at(width).height)
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        false
    }
}

pub(super) fn harness_overflow_bar_intrinsic_heights_decide_by_intrinsic_widths() {
    // The intrinsic heights decide the form by a row of each child's maximum intrinsic width
    // bounded by the width, which is the layout's row wherever each child takes that width.
    // Four words of 10 (40 in a row, 10 at the narrowest) and a 30×20 box, 8 apart: a row of
    // 78. Between 48 and 77 the row of the narrowest widths would fit and the row the layout
    // measures does not.
    let words = LineOfWords {
        word: 10.0,
        words: 4,
    };
    let tree = || {
        box_node(
            RenderOverflowBar::new()
                .with_spacing(8.0)
                .with_overflow_spacing(4.0),
        )
        .child(box_node(words).label("words"))
        .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("box"))
    };
    let unbounded_height = |width: f64| BoxConstraints::new(0.0, width, 0.0, f64::INFINITY);

    for (width, height) in [
        (200.0, 20.0),
        (78.0, 20.0),
        (77.0, 10.0 + 4.0 + 20.0),
        (60.0, 10.0 + 4.0 + 20.0),
        (35.0, 20.0 + 4.0 + 20.0),
        (30.0, 20.0 + 4.0 + 20.0),
    ] {
        let mut run = lay_out(tree(), unbounded_height(width));
        let root = run.root();
        assert_eq!(
            run.box_geometry(root).height,
            height,
            "layout height at width {width}"
        );
        assert_eq!(
            run.min_intrinsic_height(root, width),
            height,
            "minimum intrinsic height at width {width}"
        );
        assert_eq!(
            run.max_intrinsic_height(root, width),
            height,
            "maximum intrinsic height at width {width}"
        );
    }

    // A child that breaks narrower than its maximum intrinsic width: at 36 the words take 30
    // (three of four, two lines), so the layout's row of 35 beside a 5×20 box fits, while the
    // intrinsics' row of 36 + 5 does not and they answer the column's 20 + 20.
    let breaking = || {
        box_node(RenderOverflowBar::new())
            .child(box_node(words))
            .child(box_node(RenderColoredBox::red(5.0, 20.0)))
    };
    let mut run = lay_out(breaking(), unbounded_height(36.0));
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(35.0, 20.0), "the row");
    assert_eq!(run.min_intrinsic_height(root, 36.0), 40.0);
    assert_eq!(run.max_intrinsic_height(root, 36.0), 40.0);

    // A child wider than the bar is as wide as the bar in the row, so beside a child of no
    // width and with no spacing the row still fits.
    let wide = || {
        box_node(RenderOverflowBar::new())
            .child(box_node(RenderColoredBox::red(100.0, 20.0)))
            .child(box_node(RenderColoredBox::green(0.0, 10.0)))
    };
    let mut run = lay_out(wide(), unbounded_height(50.0));
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(50.0, 20.0));
    assert_eq!(run.min_intrinsic_height(root, 50.0), 20.0);
    assert_eq!(run.max_intrinsic_height(root, 50.0), 20.0);

    // The minimum intrinsic height asks each child for its minimum, the maximum for its
    // maximum.
    let mut run = RenderTester::mount(
        box_node(RenderOverflowBar::new())
            .child(box_node(RenderTestBox::new(10.0, 10.0, 5.0, 50.0)))
            .child(box_node(RenderTestBox::new(10.0, 10.0, 7.0, 70.0))),
    )
    .with_constraints(unbounded_height(100.0))
    .run_frame();
    let root = run.root();
    assert_eq!(run.min_intrinsic_height(root, 100.0), 7.0);
    assert_eq!(run.max_intrinsic_height(root, 100.0), 70.0);

    // The maximum intrinsic width is the row's, and an unbounded layout is that wide.
    let mut run = lay_out(tree(), unbounded_height(f64::INFINITY));
    let root = run.root();
    assert_eq!(run.max_intrinsic_width(root, f64::INFINITY), 78.0);
    assert_eq!(run.box_geometry(root), Size::new(78.0, 20.0));

    // The minimum intrinsic width is the widest child's narrowest, at which the column holds
    // every child inside the bar.
    let min_width = run.min_intrinsic_width(root, f64::INFINITY);
    assert_eq!(min_width, 30.0);
    let run = lay_out(tree(), unbounded_height(min_width));
    assert_eq!(run.box_geometry(run.root()).width, min_width);
    for label in ["words", "box"] {
        let id = run.id(label);
        let right = run.offset(id).dx + run.box_geometry(id).width;
        assert!(
            right <= min_width,
            "`{label}` ends at {right}, past the bar's {min_width}"
        );
    }
}

pub(super) fn harness_overflow_bar_orders_its_column_by_direction() {
    let column = |direction: VerticalDirection, alignment: OverflowBarAlignment| {
        lay_out(
            bar(RenderOverflowBar::new()
                .with_overflow_direction(direction)
                .with_overflow_alignment(alignment)),
            up_to(100.0),
        )
    };
    let column_size = Size::new(100.0, 70.0);

    let down = column(VerticalDirection::Down, OverflowBarAlignment::Start);
    assert_eq!(down.box_geometry(down.root()), column_size);
    assert_eq!(
        offsets(&down),
        [
            Offset::new(0.0, 0.0),
            Offset::new(0.0, 25.0),
            Offset::new(0.0, 40.0)
        ]
    );

    // Up: the last child takes the top, the first the bottom.
    let up = column(VerticalDirection::Up, OverflowBarAlignment::Start);
    assert_eq!(up.box_geometry(up.root()), column_size);
    assert_eq!(
        offsets(&up),
        [
            Offset::new(0.0, 50.0),
            Offset::new(0.0, 35.0),
            Offset::new(0.0, 0.0)
        ]
    );
    assert_eq!(up.hit_first(5.0, 5.0), Some(up.id("c")));
    assert_eq!(up.hit_first(5.0, 55.0), Some(up.id("a")));

    let end = column(VerticalDirection::Down, OverflowBarAlignment::End);
    assert_eq!(
        offsets(&end).map(|offset| offset.dx),
        [70.0, 60.0, 80.0],
        "End puts each child at the right of a left-to-right bar"
    );
    let center = column(VerticalDirection::Down, OverflowBarAlignment::Center);
    assert_eq!(offsets(&center).map(|offset| offset.dx), [35.0, 30.0, 40.0]);
}

pub(super) fn harness_overflow_bar_mirrors_its_row_in_rtl() {
    // The left-to-right offsets of `a`, `b` and `c` in a bar that may be 150 wide, for each
    // alignment, and the bar's width. Every gap is at least the spacing (the
    // row fits with room to spare, so no tolerance is shared out).
    let third = 40.0 / 3.0;
    let cases: [(Option<MainAxisAlignment>, f64, [f64; 3]); 7] = [
        (None, ROW_WIDTH, [0.0, 40.0, 90.0]),
        (Some(MainAxisAlignment::Start), 150.0, [0.0, 40.0, 90.0]),
        (Some(MainAxisAlignment::End), 150.0, [40.0, 80.0, 130.0]),
        (Some(MainAxisAlignment::Center), 150.0, [20.0, 60.0, 110.0]),
        (
            Some(MainAxisAlignment::SpaceBetween),
            150.0,
            [0.0, 60.0, 130.0],
        ),
        (
            Some(MainAxisAlignment::SpaceAround),
            150.0,
            [
                third / 2.0,
                third / 2.0 + 30.0 + SPACING + third,
                third / 2.0 + 30.0 + 40.0 + 2.0 * (SPACING + third),
            ],
        ),
        (
            Some(MainAxisAlignment::SpaceEvenly),
            150.0,
            [10.0, 60.0, 120.0],
        ),
    ];
    for (alignment, width, left_to_right) in cases {
        let row = |direction: TextDirection| {
            lay_out(
                bar(RenderOverflowBar::new()
                    .with_alignment(alignment)
                    .with_text_direction(direction)),
                up_to(150.0),
            )
        };
        let heights = [5.0, 10.0, 0.0];
        let ltr = row(TextDirection::Ltr);
        assert_eq!(ltr.box_geometry(ltr.root()), Size::new(width, 30.0));
        assert_near(
            offsets(&ltr),
            [0, 1, 2].map(|index| Offset::new(left_to_right[index], heights[index])),
            &format!("{alignment:?} left to right"),
        );
        let rtl = row(TextDirection::Rtl);
        assert_eq!(rtl.box_geometry(rtl.root()), Size::new(width, 30.0));
        assert_near(
            offsets(&rtl),
            [0, 1, 2].map(|index| {
                Offset::new(
                    width - left_to_right[index] - SIZES[index].width,
                    heights[index],
                )
            }),
            &format!("{alignment:?} right to left"),
        );
    }

    // A row of one child: the spread alignments have no gap to spread into, and every offset
    // is finite.
    for (alignment, width, left_to_right) in [
        (None, 30.0, 0.0),
        (Some(MainAxisAlignment::Start), 150.0, 0.0),
        (Some(MainAxisAlignment::End), 150.0, 120.0),
        (Some(MainAxisAlignment::Center), 150.0, 60.0),
        (Some(MainAxisAlignment::SpaceBetween), 150.0, 0.0),
        (Some(MainAxisAlignment::SpaceAround), 150.0, 60.0),
        (Some(MainAxisAlignment::SpaceEvenly), 150.0, 60.0),
    ] {
        for (direction, x) in [
            (TextDirection::Ltr, left_to_right),
            (TextDirection::Rtl, width - left_to_right - 30.0),
        ] {
            let run = lay_out(
                box_node(
                    RenderOverflowBar::new()
                        .with_spacing(SPACING)
                        .with_alignment(alignment)
                        .with_text_direction(direction),
                )
                .child(box_node(RenderColoredBox::red(30.0, 20.0)).label("only")),
                up_to(150.0),
            );
            assert_eq!(
                run.box_geometry(run.root()),
                Size::new(width, 20.0),
                "{alignment:?} {direction:?}"
            );
            assert_eq!(
                run.offset(run.id("only")),
                Offset::new(x, 0.0),
                "{alignment:?} {direction:?}"
            );
        }
    }

    // A bar held wider than its row starts the row at the right edge, not at the row's width.
    let rtl = lay_out(
        bar(RenderOverflowBar::new().with_text_direction(TextDirection::Rtl)),
        BoxConstraints::tight(Size::new(150.0, 40.0)),
    );
    assert_eq!(offsets(&rtl).map(|offset| offset.dx), [120.0, 70.0, 40.0]);

    // The column's Start is the right edge of a right-to-left bar, and End the left.
    let start = lay_out(
        bar(RenderOverflowBar::new().with_text_direction(TextDirection::Rtl)),
        up_to(100.0),
    );
    assert_eq!(offsets(&start).map(|offset| offset.dx), [70.0, 60.0, 80.0]);
    let end = lay_out(
        bar(RenderOverflowBar::new()
            .with_text_direction(TextDirection::Rtl)
            .with_overflow_alignment(OverflowBarAlignment::End)),
        up_to(100.0),
    );
    assert_eq!(offsets(&end).map(|offset| offset.dx), [0.0, 0.0, 0.0]);
}

/// A child with an alphabetic baseline `alphabetic` (from its top), or none.
fn with_baseline(width: f64, height: f64, alphabetic: Option<f64>) -> TreeNode {
    box_node(SizedBaselineProbe {
        box_size: Size::new(width, height),
        alphabetic_offset: alphabetic,
    })
}

/// The bar's actual baseline of `kind` after its layout.
fn actual_baseline(run: &mut FrameRun, kind: TextBaseline) -> Option<f64> {
    let root = run.root();
    edit_render_object::<RenderOverflowBar, _>(run.owner_mut(), root, |bar| {
        bar.compute_distance_to_actual_baseline(kind)
            .expect("BUG: a laid-out bar answers its baseline")
    })
}

pub(super) fn harness_overflow_bar_reports_its_highest_baseline() {
    // `a` 30×20 with its baseline at 15, `b` 40×40 at 10, `c` 20×10 with none: a row of 90.
    let tree = |bar: RenderOverflowBar| {
        box_node(bar)
            .child(with_baseline(30.0, 20.0, Some(15.0)))
            .child(with_baseline(40.0, 40.0, Some(10.0)))
            .child(with_baseline(20.0, 10.0, None))
    };
    for (case, bar, width, expected) in [
        // The row centres `a` 10 down: 25 against `b`'s 10.
        ("row", RenderOverflowBar::new(), 200.0, 10.0),
        // The column: `a` on top at 15, `b` 20 down at 30.
        ("column", RenderOverflowBar::new(), 80.0, 15.0),
        // From the bottom: `c` on top, `b` 10 down at 20, `a` 50 down at 65.
        (
            "upward column",
            RenderOverflowBar::new().with_overflow_direction(VerticalDirection::Up),
            80.0,
            20.0,
        ),
    ] {
        let constraints = up_to(width);
        let mut run = lay_out(tree(bar), constraints);
        let root = run.root();
        assert_eq!(
            actual_baseline(&mut run, TextBaseline::Alphabetic),
            Some(expected),
            "{case}: actual"
        );
        assert_eq!(
            run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
            Some(expected),
            "{case}: dry"
        );
        assert_eq!(
            actual_baseline(&mut run, TextBaseline::Ideographic),
            None,
            "{case}: no child has an ideographic baseline"
        );
        assert_eq!(
            run.dry_baseline(root, constraints, TextBaseline::Ideographic),
            None,
            "{case}: dry ideographic"
        );
    }

    // A child's non-finite baseline is left out rather than published.
    for (case, child) in [("infinite", f64::INFINITY), ("NaN", f64::NAN)] {
        let constraints = up_to(200.0);
        let mut run = lay_out(
            box_node(RenderOverflowBar::new()).child(with_baseline(30.0, 20.0, Some(child))),
            constraints,
        );
        let root = run.root();
        assert_eq!(
            actual_baseline(&mut run, TextBaseline::Alphabetic),
            None,
            "{case}: actual"
        );
        assert_eq!(
            run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
            None,
            "{case}: dry"
        );
    }

    // A dry baseline asks its children under the loosened constraints a layout hands them: a
    // centre as tall as its child is 20 tall, not the 100 the bar is held to.
    let constraints = BoxConstraints::tight(Size::new(200.0, 100.0));
    let mut run = lay_out(
        box_node(RenderOverflowBar::new()).child(
            box_node(Mounted::new(
                RenderAlign::new(Alignment::CENTER).with_height_factor(1.0),
            ))
            .child(with_baseline(30.0, 20.0, Some(15.0))),
        ),
        constraints,
    );
    let root = run.root();
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(15.0)
    );
    assert_eq!(
        run.dry_baseline(root, constraints, TextBaseline::Alphabetic),
        Some(15.0)
    );

    // A row aligned on baselines reads the bar's: the bar's 10 meets the peer's 40.
    let run = RenderTester::mount(
        box_node(Mounted::new(
            RenderFlex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Baseline)
                .with_text_baseline(TextBaseline::Alphabetic),
        ))
        .child(tree(RenderOverflowBar::new()).label("bar"))
        .child(with_baseline(10.0, 50.0, Some(40.0)).label("peer")),
    )
    .with_constraints(up_to(400.0))
    .run_frame();
    assert_eq!(run.offset(run.id("bar")), Offset::new(0.0, 30.0));
    assert_eq!(run.offset(run.id("peer")), Offset::new(90.0, 0.0));
}

pub(super) fn harness_overflow_bar_relays_out_only_for_a_changed_configuration() {
    let configured = || {
        RenderOverflowBar::new()
            .with_spacing(SPACING)
            .with_alignment(Some(MainAxisAlignment::End))
            .with_overflow_spacing(OVERFLOW_SPACING)
            .with_overflow_alignment(OverflowBarAlignment::Center)
            .with_overflow_direction(VerticalDirection::Up)
            .with_text_direction(TextDirection::Rtl)
    };
    // Laid out first, so the bar holds reported baselines the configuration does not.
    let mut run = lay_out(
        box_node(configured()).child(with_baseline(30.0, 20.0, Some(15.0))),
        up_to(120.0),
    );
    let root = run.root();
    let mut update = |configured: RenderOverflowBar| {
        edit_render_object::<RenderOverflowBar, _>(run.owner_mut(), root, |bar| {
            bar.update_configuration(configured)
        })
    };
    assert_eq!(
        update(configured()),
        RenderUpdateImpact::NONE,
        "the same configuration"
    );
    for (field, changed) in [
        ("spacing", configured().with_spacing(SPACING + 1.0)),
        ("alignment", configured().with_alignment(None)),
        (
            "overflow_spacing",
            configured().with_overflow_spacing(OVERFLOW_SPACING + 1.0),
        ),
        (
            "overflow_alignment",
            configured().with_overflow_alignment(OverflowBarAlignment::End),
        ),
        (
            "overflow_direction",
            configured().with_overflow_direction(VerticalDirection::Down),
        ),
        (
            "text_direction",
            configured().with_text_direction(TextDirection::Ltr),
        ),
    ] {
        assert_eq!(update(changed), RenderUpdateImpact::LAYOUT, "{field}");
        assert_eq!(
            update(configured()),
            RenderUpdateImpact::LAYOUT,
            "{field} back"
        );
    }

    // A changed configuration drops the recorded baselines, even one cloned from the laid-out
    // bar, which carries them; the layout it reports records them again.
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(15.0)
    );
    let impact = edit_render_object::<RenderOverflowBar, _>(run.owner_mut(), root, |bar| {
        let cloned = bar.clone().with_spacing(SPACING + 1.0);
        bar.update_configuration(cloned)
    });
    assert_eq!(impact, RenderUpdateImpact::LAYOUT);
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        None,
        "a changed configuration keeps no baseline of the last layout"
    );
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(15.0)
    );
}

/// A 30×20 leaf with its alphabetic baseline at 15 whose layout returns an error while armed.
#[derive(Debug)]
struct RefusesWhenArmed {
    armed: Rc<Cell<bool>>,
}

impl Inspect for RefusesWhenArmed {
    fn kind(&self) -> &'static str {
        "RefusesWhenArmed"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for RefusesWhenArmed {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        if self.armed.get() {
            return Err(RenderError::TextContextBusy);
        }
        Ok(ctx.constraints().constrain(Size::new(30.0, 20.0)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(Size::new(30.0, 20.0)))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(match baseline {
            TextBaseline::Alphabetic => Some(15.0),
            TextBaseline::Ideographic => None,
        })
    }
}

pub(super) fn harness_overflow_bar_reports_no_baseline_after_a_layout_that_fails() {
    let armed = Rc::new(Cell::new(false));
    let mut run = lay_out(
        box_node(RenderOverflowBar::new()).child(
            box_node(RefusesWhenArmed {
                armed: Rc::clone(&armed),
            })
            .label("leaf"),
        ),
        up_to(100.0),
    );
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(15.0)
    );

    armed.set(true);
    let (leaf, root) = (run.id("leaf"), run.root());
    run.owner_mut().mark_needs_layout(leaf);
    run.owner_mut().mark_needs_layout(root);
    assert!(
        run.try_pump().is_err(),
        "the child's refusal reaches the frame"
    );
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        None,
        "a failed layout reports no baseline, not the last pass's"
    );

    armed.set(false);
    run.owner_mut().mark_needs_layout(leaf);
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        actual_baseline(&mut run, TextBaseline::Alphabetic),
        Some(15.0),
        "the next good layout reports again"
    );
}

pub(super) fn harness_overflow_bar_describes_its_configuration() {
    let describe = |bar: RenderOverflowBar| {
        let run =
            RenderTester::mount(box_node(bar).child(box_node(RenderColoredBox::red(10.0, 10.0))))
                .with_size(Size::new(100.0, 100.0))
                .run_layout();
        let tree = run.render_snapshot();
        let node = tree
            .find_by_kind("RenderOverflowBar")
            .unique()
            .expect("one bar");
        FIELDS.map(|name| {
            let field = node.field(name).expect("described");
            (
                name,
                field.value.to_string(),
                field.unit,
                field.is_default(),
            )
        })
    };

    // Each field: its value as shown, its unit, and whether it shows as its default.
    let px = Some(Unit::LogicalPx);
    assert_eq!(
        describe(RenderOverflowBar::new()),
        [
            ("spacing", "0".to_owned(), px, true),
            ("alignment", "none".to_owned(), None, false),
            ("overflow_spacing", "0".to_owned(), px, true),
            ("overflow_alignment", "Start".to_owned(), None, true),
            ("overflow_direction", "Down".to_owned(), None, true),
            ("text_direction", "Ltr".to_owned(), None, false),
        ],
        "a bar of the defaults"
    );
    assert_eq!(
        describe(
            RenderOverflowBar::new()
                .with_spacing(6.0)
                .with_alignment(Some(MainAxisAlignment::End))
                .with_overflow_spacing(4.0)
                .with_overflow_alignment(OverflowBarAlignment::Center)
                .with_overflow_direction(VerticalDirection::Up)
                .with_text_direction(TextDirection::Rtl),
        ),
        [
            ("spacing", "6".to_owned(), px, false),
            ("alignment", "End".to_owned(), None, false),
            ("overflow_spacing", "4".to_owned(), px, false),
            ("overflow_alignment", "Center".to_owned(), None, false),
            ("overflow_direction", "Up".to_owned(), None, false),
            ("text_direction", "Rtl".to_owned(), None, false),
        ],
        "a bar with every field set"
    );
}

/// The fields the bar describes itself by, in the order it describes them.
const FIELDS: [&str; 6] = [
    "spacing",
    "alignment",
    "overflow_spacing",
    "overflow_alignment",
    "overflow_direction",
    "text_direction",
];
