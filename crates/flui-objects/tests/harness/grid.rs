//! Rows of `RenderGrid` (`crates/flui-objects/src/layout/grid.rs`): its parent data, defined in
//! `flui-objects`, places a child; flex tracks share the free room after the gaps; a content track
//! takes its widest child, as a `RenderTable` column does, and a spanning child shares its excess
//! among the tracks that can grow;
//! rows are sized at the resolved column widths; unplaced children flow in row order; overlapping
//! cells, cells past the track limit and flexing tracks on an unbounded axis are layout errors;
//! the intrinsic sizes, the dry layout and the dry baseline are the layout's; and the columns
//! mirror in RTL.
//!
//! The harness seeds only the parent-data types of `flui-rendering` at mount
//! (`ParentDataSeed`), so these rows mount the tree, write each child's `GridParentData` through
//! `PipelineOwner::update_parent_data` as the `GridCell` view does, and then lay it out.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{
    AspectRatioFactor, GridParentData, MAX_GRID_TRACKS, RenderAspectRatio, RenderBaseline,
    RenderColoredBox, RenderGrid, RenderParagraph, RenderTable, TrackSize,
};
use flui_painting::paint::Clip;
use flui_painting::typography::TextSpan;
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderError, RenderUpdateImpact,
    constraints::BoxConstraints,
    testing::{
        BoxQueryRun, LayoutRun, Probe, RenderTester, TreeNode, box_node, edit_render_object,
    },
    traits::{RenderBox, TextBaseline},
};

use super::RenderTestBox;
use super::sliver_testing::reported;

/// A child of a grid row: its node, its label and the parent data its `GridCell` would write.
struct Child {
    node: TreeNode,
    label: &'static str,
    data: Option<GridParentData>,
}

impl Child {
    /// Writes `data` as the child's parent data.
    fn at(mut self, data: GridParentData) -> Self {
        self.data = Some(data);
        self
    }
}

/// A box of `width` by `height` whose intrinsic sizes are that size.
fn leaf(label: &'static str, width: f64, height: f64) -> Child {
    node(label, box_node(RenderColoredBox::red(width, height)))
}

fn node(label: &'static str, node: TreeNode) -> Child {
    Child {
        node: node.label(label),
        label,
        data: None,
    }
}

/// `grid` over `children`, mounted under `constraints` with each child's parent data written,
/// and not laid out yet.
fn mount(
    grid: RenderGrid,
    children: impl IntoIterator<Item = Child>,
    constraints: BoxConstraints,
) -> LayoutRun {
    let mut tree = box_node(Mounted::new(grid)).label("grid");
    let mut seeds = Vec::new();
    for child in children {
        tree = tree.child(child.node);
        if let Some(data) = child.data {
            seeds.push((child.label, data));
        }
    }
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints)
        .run_mount();
    for (label, data) in seeds {
        let id = run.id(label);
        let written = run.owner_mut().update_parent_data(id, |slot| {
            slot.set(Box::new(data));
            RenderUpdateImpact::LAYOUT
        });
        assert!(written.is_some(), "the child {label} is mounted");
    }
    run
}

/// [`mount`], then laid out.
fn lay_out(
    grid: RenderGrid,
    children: impl IntoIterator<Item = Child>,
    constraints: BoxConstraints,
) -> LayoutRun {
    let mut run = mount(grid, children, constraints);
    run.relayout();
    run
}

/// [`mount`], then the first layout's result.
fn try_lay_out(
    grid: RenderGrid,
    children: impl IntoIterator<Item = Child>,
    constraints: BoxConstraints,
) -> Result<(), RenderError> {
    let mut run = mount(grid, children, constraints);
    run.owner_mut().layout_pass().run_layout()
}

/// At most `width` by `height`.
fn up_to(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::new(0.0, width, 0.0, height)
}

/// The offset and size of the node labelled `label`.
fn placed(run: &LayoutRun, label: &str) -> (Offset, Size) {
    let id = run.id(label);
    (run.offset(id), run.box_geometry(id))
}

fn grid_size(run: &LayoutRun) -> Size {
    run.box_geometry(run.id("grid"))
}

fn has_visual_overflow(run: &mut LayoutRun) -> bool {
    let id = run.id("grid");
    run.node_snapshot(id)
        .fact_as::<bool>("has_visual_overflow")
        .expect("a grid that was laid out says whether a child leaves it")
}

/// A paragraph of `text` at the default style.
fn paragraph(text: &'static str) -> RenderParagraph {
    RenderParagraph::new(TextSpan::new(text), TextDirection::Ltr)
}

/// The size `text` lays out at under `constraints`, alone.
fn paragraph_size(text: &'static str, constraints: BoxConstraints) -> Size {
    let run = RenderTester::mount(box_node(paragraph(text)).label("text"))
        .with_constraints(constraints)
        .run_layout();
    run.box_geometry(run.id("text"))
}

#[test]
fn harness_grid_places_a_child_at_the_cell_its_parent_data_names() {
    // One declared column and row; the child names column 2 of row 1, which adds two content
    // columns (the first holds nothing) and one content row.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(30.0)])
            .with_rows(vec![TrackSize::Fixed(10.0)]),
        [leaf("cell", 20.0, 15.0).at(GridParentData::new().column(2).row(1))],
        up_to(400.0, 400.0),
    );
    assert_eq!(
        placed(&run, "cell"),
        (Offset::new(30.0, 10.0), Size::new(20.0, 15.0)),
        "the cell its parent data names, past an empty implicit column"
    );
    assert_eq!(grid_size(&run), Size::new(50.0, 25.0));
    assert_eq!(run.hit_first(35.0, 15.0), Some(run.id("cell")));
    assert_eq!(run.hit_first(5.0, 5.0), None, "no child there");
    let snapshot = run.node_snapshot(run.id("cell"));
    assert_eq!(snapshot.get::<u64>("parent.column"), Ok(2));
    assert_eq!(snapshot.get::<u64>("parent.row"), Ok(1));
    assert_eq!(
        GridParentData::new().column_span(0).row_span(0),
        GridParentData::new(),
        "a span of 0 spans one track"
    );

    // A child aligned past its cell reaches the next cell; the later child, painted over it, is
    // the one hit there.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fixed(20.0); 2]),
        [
            leaf("reaching", 10.0, 10.0).at(GridParentData::new()
                .row(0)
                .column(0)
                .alignment(AlignmentGeometry::Absolute(Alignment::new(3.0, -1.0)))),
            leaf("next", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "reaching").0, Offset::new(20.0, 0.0));
    assert_eq!(placed(&run, "next").0, Offset::new(20.0, 0.0));
    assert_eq!(run.hit_first(25.0, 5.0), Some(run.id("next")));

    // A cell that names only its column starts in row 0, above a second declared row.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(10.0); 3])
            .with_rows(vec![TrackSize::Fixed(10.0); 2]),
        [leaf("column_only", 10.0, 10.0).at(GridParentData::new().column(2))],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "column_only").0, Offset::new(20.0, 0.0));
}

#[test]
fn harness_grid_shares_free_space_among_fraction_tracks() {
    // 300 wide: the fixed column and the two gaps take 60, and the flex columns share the 240
    // left one to three. 120 tall: the gap takes 20, and the two rows share the 100 left.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![
                TrackSize::Fixed(40.0),
                TrackSize::Flex(1.0),
                TrackSize::Flex(3.0),
            ])
            .with_rows(vec![TrackSize::Flex(1.0), TrackSize::Flex(1.0)])
            .with_column_gap(10.0)
            .with_row_gap(20.0),
        [
            leaf("a", 20.0, 20.0),
            leaf("wide", 100.0, 20.0),
            leaf("c", 20.0, 20.0),
            leaf("d", 20.0, 20.0),
            leaf("e", 20.0, 20.0),
            leaf("f", 20.0, 20.0),
        ],
        up_to(300.0, 120.0),
    );
    assert_eq!(grid_size(&run), Size::new(300.0, 120.0));
    for (label, at) in [
        ("a", Offset::new(0.0, 0.0)),
        ("wide", Offset::new(50.0, 0.0)),
        ("c", Offset::new(120.0, 0.0)),
        ("d", Offset::new(0.0, 70.0)),
        ("e", Offset::new(50.0, 70.0)),
        ("f", Offset::new(120.0, 70.0)),
    ] {
        assert_eq!(placed(&run, label).0, at, "{label}");
    }
    assert_eq!(
        placed(&run, "wide").1,
        Size::new(60.0, 20.0),
        "a flex track has no content floor: the 100-wide child gets its 60"
    );

    // With no flex track, the tracks grow equally to the minimum width left after the gap: two
    // columns of 20 under a minimum of 100, a maximum of 200 and a gap of 10 are 45 each.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(20.0); 2])
            .with_column_gap(10.0),
        [leaf("left", 10.0, 10.0), leaf("right", 10.0, 10.0)],
        BoxConstraints::new(100.0, 200.0, 0.0, 100.0),
    );
    assert_eq!(placed(&run, "right").0, Offset::new(55.0, 0.0));

    // A fraction is a share of the maximum less the gaps: two halves 10 apart under 100 are 45
    // each and fill it, not 50 each and 110.
    let mut run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fraction(0.5); 2])
            .with_rows(vec![TrackSize::Fraction(0.5); 2])
            .with_column_gap(10.0)
            .with_row_gap(20.0),
        [
            leaf("a", 10.0, 10.0),
            leaf("b", 10.0, 10.0),
            leaf("c", 10.0, 10.0),
        ],
        up_to(100.0, 100.0),
    );
    assert_eq!(placed(&run, "b").0, Offset::new(55.0, 0.0));
    assert_eq!(placed(&run, "c").0, Offset::new(0.0, 60.0));
    assert_eq!(grid_size(&run), Size::new(100.0, 100.0));
    assert!(!has_visual_overflow(&mut run));

    // Gaps wider than the maximum leave no room: the halves are 0 wide, not negative, and the
    // second starts after the gap.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fraction(0.5); 2])
            .with_column_gap(150.0),
        [leaf("a", 10.0, 10.0), leaf("b", 10.0, 10.0)],
        up_to(100.0, 100.0),
    );
    assert_eq!(placed(&run, "b").0, Offset::new(150.0, 0.0));

    // A negative or NaN length or fraction is zero, and so is a flex factor that is negative or
    // not finite: no cell is negative, so no child is offered a maximum below its minimum, and
    // the one valid flex takes the room.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![
            TrackSize::Fixed(-10.0),
            TrackSize::Fixed(f64::NAN),
            TrackSize::Fraction(f64::NAN),
            TrackSize::min(TrackSize::Fixed(-5.0), TrackSize::Fixed(10.0)),
            TrackSize::Flex(-1.0),
            TrackSize::Intrinsic {
                flex: Some(f64::INFINITY),
            },
            TrackSize::Flex(2.0),
        ]),
        [
            leaf("negative", 10.0, 10.0),
            leaf("nan", 10.0, 10.0),
            leaf("nan_fraction", 10.0, 10.0),
            leaf("min", 10.0, 10.0),
            leaf("negative_flex", 10.0, 10.0),
            leaf("infinite_flex", 10.0, 10.0),
            leaf("flex", 10.0, 10.0),
        ],
        up_to(100.0, 100.0),
    );
    for label in ["negative", "nan", "nan_fraction", "min", "negative_flex"] {
        assert_eq!(
            placed(&run, label),
            (Offset::ZERO, Size::new(0.0, 10.0)),
            "{label}"
        );
    }
    assert_eq!(
        placed(&run, "infinite_flex"),
        (Offset::ZERO, Size::new(10.0, 10.0)),
        "a content track keeps its content as its floor"
    );
    assert_eq!(placed(&run, "flex").0, Offset::new(10.0, 0.0));
    assert_eq!(grid_size(&run), Size::new(100.0, 10.0));

    // A content track with a flex grows past its content into the free room: 200 less the fixed
    // 20 leaves 180 for the 30-wide child's column.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![
            TrackSize::Intrinsic { flex: Some(1.0) },
            TrackSize::Fixed(20.0),
        ]),
        [leaf("content", 30.0, 10.0), leaf("fixed", 10.0, 10.0)],
        up_to(200.0, 100.0),
    );
    assert_eq!(placed(&run, "fixed").0, Offset::new(180.0, 0.0));

    // `min(40, content)` is the content up to 40.
    for (width, column) in [(60.0, 40.0), (25.0, 25.0)] {
        let run = lay_out(
            RenderGrid::new().with_columns(vec![
                TrackSize::min(TrackSize::Fixed(40.0), TrackSize::Intrinsic { flex: None }),
                TrackSize::Fixed(10.0),
            ]),
            [leaf("content", width, 10.0), leaf("beside", 10.0, 10.0)],
            up_to(400.0, 100.0),
        );
        assert_eq!(placed(&run, "beside").0.dx, column, "a child {width} wide");
    }
}

#[test]
fn harness_grid_sizes_a_content_track_to_its_widest_child() {
    // Column 0 takes its widest child, 70; a child whose intrinsic width is unbounded counts as
    // none and does not stretch it. Each content row takes its tallest child.
    let grid = || {
        RenderGrid::new().with_columns(vec![
            TrackSize::Intrinsic { flex: None },
            TrackSize::Fixed(50.0),
        ])
    };
    let children = || {
        [
            leaf("a", 30.0, 10.0),
            leaf("b", 40.0, 10.0),
            leaf("c", 70.0, 25.0),
            leaf("d", 10.0, 5.0),
            node(
                "unbounded",
                box_node(RenderTestBox::new(5.0, f64::INFINITY, 8.0, 8.0)),
            ),
            leaf("f", 10.0, 5.0),
        ]
    };
    let mut run = lay_out(grid(), children(), up_to(400.0, 400.0));
    assert_eq!(grid_size(&run), Size::new(120.0, 43.0));
    for (label, at) in [
        ("a", Offset::new(0.0, 0.0)),
        ("b", Offset::new(70.0, 0.0)),
        ("c", Offset::new(0.0, 10.0)),
        ("d", Offset::new(70.0, 10.0)),
        ("unbounded", Offset::new(0.0, 35.0)),
        ("f", Offset::new(70.0, 35.0)),
    ] {
        assert_eq!(placed(&run, label).0, at, "{label}");
    }
    assert_eq!(placed(&run, "unbounded").1, Size::new(70.0, 8.0));
    assert!(!has_visual_overflow(&mut run), "everything fits in 400");

    // 100 wide: the content column cannot shrink below its widest child, so the fixed column
    // lies past the grid's right edge, which clips it.
    let mut narrow = lay_out(grid(), children(), up_to(100.0, 400.0));
    assert_eq!(grid_size(&narrow), Size::new(100.0, 43.0));
    assert_eq!(
        placed(&narrow, "b"),
        (Offset::new(70.0, 0.0), Size::new(40.0, 10.0))
    );
    assert!(
        has_visual_overflow(&mut narrow),
        "the 50-wide column ends at 120"
    );
    assert_eq!(
        narrow.hit_first(95.0, 5.0),
        Some(narrow.id("b")),
        "inside the grid"
    );
    assert_eq!(
        narrow.hit_first(105.0, 5.0),
        None,
        "past the grid's edge, where it clips"
    );

    // The child asking for unbounded room leaves the column at its other child's widest (60),
    // not at the floor (20) an unbounded column would shrink to.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![
            TrackSize::Intrinsic { flex: None },
            TrackSize::Fixed(10.0),
        ]),
        [
            node(
                "ranged",
                box_node(RenderTestBox::new(20.0, 60.0, 10.0, 10.0)),
            ),
            leaf("beside", 10.0, 10.0),
            node(
                "unbounded",
                box_node(RenderTestBox::new(5.0, f64::INFINITY, 8.0, 8.0)),
            ),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "beside").0, Offset::new(60.0, 0.0));

    // A combinator over a content operand reads its children too: `max(10, content)` over a
    // 30-wide child is 30.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![
            TrackSize::max(TrackSize::Fixed(10.0), TrackSize::Intrinsic { flex: None }),
            TrackSize::Fixed(10.0),
        ]),
        [leaf("wide", 30.0, 10.0), leaf("beside", 10.0, 10.0)],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "beside").0, Offset::new(30.0, 0.0));

    // With no spans, the columns are the ones `RenderTable` computes for the same tracks and
    // cells: three full rows whose content column holds a child that can shrink from 90 to 20,
    // at a width where it takes its widest (400) and one where it shrinks (100).
    let rows = || {
        [
            leaf("a", 30.0, 10.0),
            leaf("b", 40.0, 10.0),
            node(
                "ranged",
                box_node(RenderTestBox::new(20.0, 90.0, 10.0, 10.0)),
            ),
            leaf("d", 10.0, 5.0),
            leaf("e", 25.0, 10.0),
            leaf("f", 10.0, 5.0),
        ]
    };
    let mut columns = Vec::new();
    for max_width in [400.0, 100.0] {
        let grid = lay_out(grid(), rows(), up_to(max_width, 400.0));
        let mut table = box_node(Mounted::new(RenderTable::new([
            TrackSize::Intrinsic { flex: None },
            TrackSize::Fixed(50.0),
        ])))
        .label("table");
        for child in rows() {
            table = table.child(child.node);
        }
        let table = RenderTester::mount(table)
            .with_constraints(up_to(max_width, 400.0))
            .run_layout();
        for label in ["a", "b", "ranged", "d", "e", "f"] {
            assert_eq!(
                placed(&grid, label).0,
                table.offset(table.id(label)),
                "{label} at {max_width}"
            );
        }
        assert_eq!(
            grid_size(&grid).width,
            table.box_geometry(table.id("table")).width,
            "{max_width}"
        );
        columns.push(placed(&grid, "f").0.dx);
    }
    assert_eq!(columns, [90.0, 50.0], "the content column shrinks at 100");
}

#[test]
fn harness_grid_shares_the_width_of_a_spanning_child_among_its_tracks() {
    // Two content columns of 40 and 60 and a fixed one of 20, 10 apart. A 200-wide child over
    // the two content columns needs 90 more than their 110, and each takes 45 (85 and 105). A
    // 200-wide child over the second content column and the fixed one needs 65 more than their
    // 135, and only the content column grows (170).
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fixed(20.0),
            ])
            .with_column_gap(10.0),
        [
            leaf("a", 40.0, 10.0),
            leaf("b", 60.0, 10.0),
            leaf("both", 200.0, 10.0).at(GridParentData::new().row(1).column_span(2)),
            leaf("with_fixed", 200.0, 10.0)
                .at(GridParentData::new().row(2).column(1).column_span(2)),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(
        placed(&run, "b").0,
        Offset::new(95.0, 0.0),
        "column 0 is 85"
    );
    assert_eq!(
        placed(&run, "with_fixed"),
        (Offset::new(95.0, 20.0), Size::new(200.0, 10.0))
    );
    assert_eq!(
        grid_size(&run).width,
        85.0 + 170.0 + 20.0 + 20.0,
        "column 1 is 170"
    );

    // A content column and a flex one: the 200-wide child's excess, 160, is shared by both, and
    // the content column keeps its 80; the flex column takes the room left.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![
            TrackSize::Intrinsic { flex: None },
            TrackSize::Flex(1.0),
        ]),
        [
            leaf("a", 40.0, 10.0),
            leaf("b", 10.0, 10.0),
            leaf("span", 200.0, 10.0).at(GridParentData::new().row(1).column_span(2)),
        ],
        up_to(300.0, 400.0),
    );
    assert_eq!(placed(&run, "b").0, Offset::new(120.0, 0.0));
    assert_eq!(placed(&run, "b").1, Size::new(10.0, 10.0));
    assert_eq!(grid_size(&run).width, 300.0);

    // The narrower spans share first, whatever the child order. Over three content columns,
    // `pair` (120 over columns 0 and 1) makes them 60 and 60; `narrow` (10 over columns 1 and 2)
    // fits and shrinks nothing; `all` (150 over the three) then needs 30 more and each takes 10:
    // columns of 70, 70 and 10. Taken in child order, `all` would make them 50 each first.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Intrinsic { flex: None }; 3]),
        [
            leaf("all", 150.0, 10.0).at(GridParentData::new().row(0).column_span(3)),
            leaf("pair", 120.0, 10.0).at(GridParentData::new().row(1).column_span(2)),
            leaf("narrow", 10.0, 10.0).at(GridParentData::new().row(2).column(1).column_span(2)),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(grid_size(&run).width, 150.0);
    assert_eq!(placed(&run, "narrow").0, Offset::new(70.0, 20.0));

    // A span over a fraction column reads the fraction of the room the gaps leave: half of 90 is
    // 45, so the 80-wide child over it, the gap and a content column needs 25 more, which the
    // content column takes.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![
                TrackSize::Fraction(0.5),
                TrackSize::Intrinsic { flex: None },
            ])
            .with_column_gap(10.0),
        [
            leaf("wide", 80.0, 10.0).at(GridParentData::new().row(0).column_span(2)),
            leaf("beside", 10.0, 10.0).at(GridParentData::new().row(1).column(1)),
        ],
        up_to(100.0, 100.0),
    );
    assert_eq!(placed(&run, "beside").0, Offset::new(55.0, 10.0));
    assert_eq!(grid_size(&run).width, 80.0);
}

#[test]
fn harness_grid_sizes_rows_after_columns() {
    // The paragraph wraps in its 80-wide column, so its row is as tall as the paragraph at 80,
    // not at the width it would take alone; the centred box beside it is centred in that row.
    const TEXT: &str = "a grid sizes its rows after its columns";
    let wrapped = paragraph_size(TEXT, up_to(80.0, f64::INFINITY));
    let one_line = paragraph_size(TEXT, up_to(f64::INFINITY, f64::INFINITY));
    assert!(
        wrapped.height > one_line.height,
        "the text wraps at 80: {wrapped:?} against {one_line:?}"
    );
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![
                TrackSize::Fixed(80.0),
                TrackSize::Intrinsic { flex: None },
            ])
            .with_row_gap(5.0),
        [
            node("text", box_node(paragraph(TEXT))),
            leaf("centred", 30.0, 12.0).at(GridParentData::new()
                .column(1)
                .row(0)
                .alignment(AlignmentGeometry::Absolute(Alignment::CENTER))),
            leaf("below", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "text"), (Offset::ZERO, wrapped));
    assert_eq!(
        placed(&run, "centred").0,
        Offset::new(80.0, (wrapped.height - 12.0) / 2.0)
    );
    assert_eq!(
        placed(&run, "below").0,
        Offset::new(0.0, wrapped.height + 5.0)
    );
    assert_eq!(
        grid_size(&run),
        Size::new(110.0, wrapped.height + 5.0 + 10.0)
    );
}

#[test]
fn harness_grid_places_unplaced_children_in_row_order() {
    // Three columns of 10. `named` takes (row 0, column 1) first. `a` takes the first free
    // cell, (0, 0); `pair` spans two, does not fit before `named` or after it, and takes the
    // first two cells of row 1; `c` the next free cell, (1, 2); `d` wraps to row 2. `row_only`
    // names row 3 and starts at column 0. No unplaced child goes back to an earlier hole.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 3]),
        [
            leaf("a", 10.0, 10.0),
            leaf("named", 10.0, 10.0).at(GridParentData::new().row(0).column(1)),
            leaf("pair", 20.0, 10.0).at(GridParentData::new().column_span(2)),
            leaf("c", 10.0, 10.0),
            leaf("d", 10.0, 10.0),
            leaf("row_only", 10.0, 10.0).at(GridParentData::new().row(3)),
        ],
        up_to(400.0, 400.0),
    );
    for (label, at) in [
        ("a", Offset::new(0.0, 0.0)),
        ("named", Offset::new(10.0, 0.0)),
        ("pair", Offset::new(0.0, 10.0)),
        ("c", Offset::new(20.0, 10.0)),
        ("d", Offset::new(0.0, 20.0)),
        ("row_only", Offset::new(0.0, 30.0)),
    ] {
        assert_eq!(placed(&run, label).0, at, "{label}");
    }
    assert_eq!(placed(&run, "pair").1, Size::new(20.0, 10.0));
    assert_eq!(grid_size(&run), Size::new(30.0, 40.0));

    // A span wider than the declared columns widens the grid it flows in.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0)]),
        [
            leaf("wide", 30.0, 10.0).at(GridParentData::new().column_span(3)),
            leaf("next", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "wide"), (Offset::ZERO, Size::new(30.0, 10.0)));
    assert_eq!(placed(&run, "next").0, Offset::new(0.0, 10.0));

    // Four columns, `named` at (0, 1): `pair` cannot start at column 0 and takes columns 2 and 3,
    // leaving (0, 0) empty; `after` follows it into row 1 rather than going back to that hole.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 4]),
        [
            leaf("named", 10.0, 10.0).at(GridParentData::new().row(0).column(1)),
            leaf("pair", 20.0, 10.0).at(GridParentData::new().column_span(2)),
            leaf("after", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "pair").0, Offset::new(20.0, 0.0));
    assert_eq!(placed(&run, "after").0, Offset::new(0.0, 10.0));

    // An unplaced child that spans two rows holds its column in the next row too: in two columns
    // `tall` takes (0, 0) and (1, 0), `a` takes (0, 1), `b` finds (1, 0) taken and takes (1, 1),
    // and `c` wraps to row 2.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 2]),
        [
            leaf("tall", 10.0, 20.0).at(GridParentData::new().row_span(2)),
            leaf("a", 10.0, 10.0),
            leaf("b", 10.0, 10.0),
            leaf("c", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    for (label, at) in [
        ("tall", Offset::new(0.0, 0.0)),
        ("a", Offset::new(10.0, 0.0)),
        ("b", Offset::new(10.0, 10.0)),
        ("c", Offset::new(0.0, 20.0)),
    ] {
        assert_eq!(placed(&run, label).0, at, "{label}");
    }
    assert_eq!(grid_size(&run), Size::new(20.0, 30.0));

    // A row the cursor scans from column 0 and finds blocked at every column is blocked until
    // the lowest end of what blocked it: `low` ends at row 2 and `deep` at row 4, so the flowed
    // child takes row 2, column 0, as stepping one row at a time would.
    let rows_of_ten = || RenderGrid::new().with_implicit_track(TrackSize::Fixed(10.0));
    let run = lay_out(
        rows_of_ten(),
        [
            leaf("low", 10.0, 10.0).at(GridParentData::new().column(0).row_span(2)),
            leaf("deep", 10.0, 10.0).at(GridParentData::new().column(1).row_span(4)),
            leaf("flowed", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "flowed").0, Offset::new(0.0, 20.0));
    // A row scanned from a later column is not: `first` ends after row 0, so `second`, blocked
    // in row 0 from column 1 on, takes column 0 of row 1, not row 5.
    let run = lay_out(
        rows_of_ten(),
        [
            leaf("first", 10.0, 10.0),
            leaf("wide", 20.0, 10.0).at(GridParentData::new().column(1).column_span(2).row_span(5)),
            leaf("second", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "second").0, Offset::new(0.0, 10.0));
    // Many columns blocked to the last row: the cursor jumps to it in one step, where probing
    // row by row would test the 400 blocking cells at each of 65 535 rows.
    let mut children = (0..400_usize)
        .map(|column| {
            // The harness finds a child by its label, so each is distinct.
            let label: &'static str = Box::leak(format!("column {column}").into_boxed_str());
            leaf(label, 1.0, 1.0).at(GridParentData::new()
                .column(column)
                .row_span(MAX_GRID_TRACKS - 1))
        })
        .collect::<Vec<Child>>();
    children.push(leaf("last", 1.0, 1.0));
    let run = lay_out(
        RenderGrid::new().with_implicit_track(TrackSize::Fixed(1.0)),
        children,
        up_to(400.0, 400.0),
    );
    assert_eq!(
        placed(&run, "last").0,
        Offset::new(0.0, (MAX_GRID_TRACKS - 1) as f64)
    );
}

#[test]
fn harness_grid_refuses_overlapping_explicit_cells() {
    let columns = || RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 2]);
    let refused = try_lay_out(
        columns(),
        [
            leaf("wide", 20.0, 10.0).at(GridParentData::new().row(0).column_span(2)),
            leaf("under", 10.0, 10.0).at(GridParentData::new().row(0).column(1)),
        ],
        up_to(400.0, 400.0),
    );
    assert!(
        matches!(
            refused,
            Err(RenderError::OverlappingChildren {
                render_object: "RenderGrid",
                first: 0,
                second: 1,
            })
        ),
        "{refused:?}"
    );
    // A grid that is laid out as a root and refuses again names what overlaps then.
    let cell = |column| GridParentData::new().row(0).column(column);
    let mut run = mount(
        columns(),
        [
            leaf("first", 10.0, 10.0).at(cell(0)),
            leaf("second", 10.0, 10.0).at(cell(0)),
            leaf("third", 10.0, 10.0).at(cell(1)),
        ],
        up_to(400.0, 400.0),
    );
    assert!(run.owner_mut().layout_pass().run_layout().is_err());
    let second = run.id("second");
    let _ = run.owner_mut().update_parent_data(second, |slot| {
        slot.set(Box::new(cell(1)));
        RenderUpdateImpact::LAYOUT
    });
    let (again, log) = reported(|| run.owner_mut().layout_pass().run_layout());
    assert!(
        again.is_ok(),
        "the frame goes on without the grid: {again:?}"
    );
    assert!(
        log.contains("OverlappingChildren { render_object: \"RenderGrid\", first: 1, second: 2 }"),
        "{log}"
    );
    // Neighbours that share an edge do not overlap.
    let run = lay_out(
        columns(),
        [
            leaf("left", 10.0, 10.0).at(GridParentData::new().row(0).column(0)),
            leaf("right", 10.0, 10.0).at(GridParentData::new().row(0).column(1)),
            leaf("below", 10.0, 10.0).at(GridParentData::new().row(1).column(0)),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "right").0, Offset::new(10.0, 0.0));
    assert_eq!(placed(&run, "below").0, Offset::new(0.0, 10.0));
}

#[test]
fn harness_grid_refuses_a_cell_past_its_track_limit() {
    let refused = |data: GridParentData| {
        try_lay_out(
            RenderGrid::new(),
            [leaf("cell", 10.0, 10.0).at(data)],
            up_to(400.0, 400.0),
        )
    };
    for (case, data) in [
        (
            "a column past it",
            GridParentData::new().column(MAX_GRID_TRACKS),
        ),
        ("a row past it", GridParentData::new().row(MAX_GRID_TRACKS)),
        (
            "a span reaching past it",
            GridParentData::new()
                .column(MAX_GRID_TRACKS - 1)
                .column_span(2),
        ),
        ("an unplaced span wider than it", {
            GridParentData::new().column_span(MAX_GRID_TRACKS + 1)
        }),
    ] {
        assert!(
            matches!(
                refused(data),
                Err(RenderError::ContractViolation {
                    render_object: "RenderGrid",
                    ..
                })
            ),
            "{case}"
        );
    }
    // The largest span after an unplaced child is refused, not carried into the cursor's sum.
    let refused = try_lay_out(
        RenderGrid::new(),
        [
            leaf("first", 10.0, 10.0),
            leaf("huge", 10.0, 10.0).at(GridParentData::new().column_span(usize::MAX)),
        ],
        up_to(400.0, 400.0),
    );
    assert!(
        matches!(
            refused,
            Err(RenderError::ContractViolation {
                render_object: "RenderGrid",
                ..
            })
        ),
        "{refused:?}"
    );
    // A grid that declares more tracks than the limit, on either axis.
    let past = vec![TrackSize::Fixed(0.0); MAX_GRID_TRACKS + 1];
    for (case, grid) in [
        ("more columns", RenderGrid::new().with_columns(past.clone())),
        ("more rows", RenderGrid::new().with_rows(past)),
    ] {
        let refused = try_lay_out(grid, [leaf("cell", 10.0, 10.0)], up_to(400.0, 400.0));
        assert!(
            matches!(
                refused,
                Err(RenderError::ContractViolation {
                    render_object: "RenderGrid",
                    ..
                })
            ),
            "{case}: {refused:?}"
        );
    }
    // The last track itself is allowed, on both axes, and so are as many declared tracks.
    let run = lay_out(
        RenderGrid::new(),
        [leaf("last", 10.0, 10.0).at(GridParentData::new()
            .column(MAX_GRID_TRACKS - 1)
            .row(MAX_GRID_TRACKS - 1))],
        up_to(400.0, 400.0),
    );
    assert_eq!(
        placed(&run, "last").0,
        Offset::ZERO,
        "the tracks before it hold nothing"
    );
    let all = vec![TrackSize::Fixed(0.0); MAX_GRID_TRACKS];
    let run = lay_out(
        RenderGrid::new().with_columns(all.clone()).with_rows(all),
        [leaf("first", 10.0, 10.0)],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "first").1, Size::ZERO, "a cell of 0 by 0");
}

#[test]
fn harness_grid_intrinsics_match_its_layout() {
    // Two content columns 8 apart, rows 4 apart, holding boxes whose widest and narrowest
    // widths differ, a child that spans both, two paragraphs, which give the grid a baseline,
    // and a box half as tall as it is wide, whose height follows its column's width.
    let tree = || {
        [
            node("a", box_node(RenderTestBox::new(20.0, 50.0, 10.0, 10.0))),
            node("b", box_node(RenderTestBox::new(30.0, 40.0, 12.0, 12.0))),
            node("span", box_node(RenderTestBox::new(60.0, 120.0, 6.0, 6.0)))
                .at(GridParentData::new().row(1).column_span(2)),
            node("upper", box_node(paragraph("upper"))).at(GridParentData::new()
                .row(2)
                .column(1)
                .alignment(AlignmentGeometry::Absolute(Alignment::BOTTOM_RIGHT))),
            node("lower", box_node(paragraph("lower words"))).at(GridParentData::new().row(3)),
            node(
                "half",
                box_node(Mounted::new(RenderAspectRatio::new(
                    AspectRatioFactor::new_unchecked(2.0),
                ))),
            )
            .at(GridParentData::new().row(4)),
        ]
    };
    // The upper paragraph's own baseline, laid out alone.
    let own_baseline = |kind| {
        let mut run = RenderTester::mount(box_node(paragraph("upper")).label("text"))
            .with_constraints(up_to(1000.0, 1000.0))
            .run_layout();
        let id = run.id("text");
        edit_render_object::<RenderParagraph, _>(run.owner_mut(), id, |text| {
            text.compute_distance_to_actual_baseline(kind)
                .expect("BUG: a laid-out paragraph answers its baseline")
        })
        .expect("a paragraph has a baseline")
    };
    let grid = || {
        RenderGrid::new()
            .with_columns(vec![TrackSize::Intrinsic { flex: None }; 2])
            .with_column_gap(8.0)
            .with_row_gap(4.0)
    };
    let mut queries = lay_out(grid(), tree(), up_to(1000.0, 1000.0));
    let id = queries.id("grid");
    let widest = queries.max_intrinsic_width(id, f64::INFINITY);
    let narrowest = queries.min_intrinsic_width(id, f64::INFINITY);
    assert!(narrowest < widest, "{narrowest} against {widest}");

    for constraints in [
        up_to(1000.0, 1000.0),
        up_to(narrowest, 1000.0),
        up_to(90.0, 1000.0),
        BoxConstraints::tight(Size::new(200.0, 300.0)),
        BoxConstraints::new(0.0, 100.0, 0.0, 20.0),
    ] {
        let mut run = lay_out(grid(), tree(), constraints);
        let id = run.id("grid");
        let size = run.box_geometry(id);
        assert_eq!(run.dry_layout(id, constraints), size, "{constraints:?}");
        for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
            let actual = run.baseline(id, kind);
            assert_eq!(
                actual,
                Some(placed(&run, "upper").0.dy + own_baseline(kind)),
                "the highest baseline, the upper paragraph's: {kind:?} under {constraints:?}"
            );
            assert_eq!(
                run.dry_baseline(id, constraints, kind),
                actual,
                "{kind:?} under {constraints:?}"
            );
        }
        if constraints.max_height >= 1000.0 {
            // Unbounded enough: the height is the rows' intrinsic height at the laid-out width.
            assert_eq!(
                run.max_intrinsic_height(id, size.width),
                size.height,
                "{constraints:?}"
            );
            assert_eq!(
                run.min_intrinsic_height(id, size.width),
                size.height,
                "{constraints:?}"
            );
        }
    }
    assert_eq!(
        grid_size(&lay_out(grid(), tree(), up_to(1000.0, 1000.0))).width,
        widest
    );
    assert_eq!(
        grid_size(&lay_out(grid(), tree(), up_to(narrowest, 1000.0))).width,
        narrowest
    );
    assert!(
        !has_visual_overflow(&mut lay_out(grid(), tree(), up_to(narrowest, 1000.0))),
        "at its narrowest each column shrinks to its floor and every child fits"
    );

    // Under a tight width above the natural one the content columns grow to it, and the half-tall
    // box with them: the intrinsic heights at that width are the height it lays out at.
    for width in [200.0, widest + 40.0] {
        let constraints = BoxConstraints::new(width, width, 0.0, f64::INFINITY);
        let mut run = lay_out(grid(), tree(), constraints);
        let id = run.id("grid");
        let size = run.box_geometry(id);
        assert_eq!(size.width, width);
        assert_eq!(run.max_intrinsic_height(id, width), size.height, "{width}");
        assert_eq!(run.min_intrinsic_height(id, width), size.height, "{width}");
    }

    // A flex column is as wide as the width asked about: the paragraph wraps at 120 there, as it
    // does in the layout.
    const TEXT: &str = "a flex column is as wide as the width asked about";
    let wrapped = paragraph_size(TEXT, up_to(120.0, f64::INFINITY)).height;
    assert!(wrapped > paragraph_size(TEXT, up_to(f64::INFINITY, f64::INFINITY)).height);
    let mut run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Flex(1.0)]),
        [node("text", box_node(paragraph(TEXT)))],
        BoxConstraints::new(120.0, 120.0, 0.0, f64::INFINITY),
    );
    let id = run.id("grid");
    assert_eq!(run.box_geometry(id).height, wrapped);
    assert_eq!(run.max_intrinsic_height(id, 120.0), wrapped);
    assert_eq!(run.min_intrinsic_height(id, 120.0), wrapped);
}

#[test]
fn harness_grid_mirrors_its_columns_in_rtl() {
    // Columns of 30 and 50, 10 apart: 90 wide. In RTL column 0 is the rightmost (60..90) and a
    // directional alignment's start is a cell's right edge; an absolute alignment stays put.
    let children = || {
        [
            leaf("a", 10.0, 10.0),
            leaf("b", 10.0, 10.0),
            leaf("span", 20.0, 10.0).at(GridParentData::new().row(1).column_span(2)),
            leaf("left", 10.0, 10.0).at(GridParentData::new()
                .row(2)
                .alignment(AlignmentGeometry::Absolute(Alignment::TOP_LEFT))),
            leaf("end", 10.0, 10.0).at(GridParentData::new().row(3).alignment(
                AlignmentGeometry::Directional(AlignmentDirectional::TOP_END),
            )),
        ]
    };
    let grid = |direction| {
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(30.0), TrackSize::Fixed(50.0)])
            .with_column_gap(10.0)
            .with_text_direction(direction)
    };
    for (direction, expected) in [
        (
            TextDirection::Ltr,
            [
                ("a", 0.0),
                ("b", 40.0),
                ("span", 0.0),
                ("left", 0.0),
                ("end", 20.0),
            ],
        ),
        (
            TextDirection::Rtl,
            [
                ("a", 80.0),
                ("b", 40.0),
                ("span", 70.0),
                ("left", 60.0),
                ("end", 60.0),
            ],
        ),
    ] {
        let run = lay_out(grid(direction), children(), up_to(200.0, 200.0));
        assert_eq!(grid_size(&run).width, 90.0);
        for (label, x) in expected {
            assert_eq!(placed(&run, label).0.dx, x, "{label} in {direction:?}");
        }
    }
}

#[test]
fn harness_grid_of_flex_tracks_under_an_unbounded_axis_is_a_layout_error() {
    let unbounded_width = BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0);
    let unbounded_height = BoxConstraints::new(0.0, 100.0, 0.0, f64::INFINITY);
    let refused = |grid: RenderGrid, constraints| {
        matches!(
            try_lay_out(grid, [leaf("cell", 10.0, 10.0)], constraints),
            Err(RenderError::UnboundedConstraint {
                render_object: "RenderGrid"
            })
        )
    };
    for (case, grid) in [
        (
            "a flex column",
            RenderGrid::new().with_columns(vec![TrackSize::Flex(1.0)]),
        ),
        (
            "a content column with a flex",
            RenderGrid::new().with_columns(vec![TrackSize::Intrinsic { flex: Some(1.0) }]),
        ),
        (
            "a fixed minimum with a flex",
            RenderGrid::new().with_columns(vec![TrackSize::max(
                TrackSize::Fixed(10.0),
                TrackSize::Flex(1.0),
            )]),
        ),
        (
            "an implicit flex column",
            RenderGrid::new()
                .with_rows(vec![TrackSize::Fixed(10.0)])
                .with_implicit_track(TrackSize::Flex(1.0)),
        ),
    ] {
        assert!(refused(grid, unbounded_width), "{case}");
    }
    assert!(
        refused(
            RenderGrid::new().with_rows(vec![TrackSize::Flex(1.0)]),
            unbounded_height
        ),
        "a flex row under an unbounded height"
    );
    // The same tracks under a bounded maximum, and content and fixed tracks under an unbounded
    // one, lay out.
    for (grid, constraints) in [
        (
            RenderGrid::new().with_columns(vec![TrackSize::Flex(1.0)]),
            unbounded_height,
        ),
        (
            RenderGrid::new().with_rows(vec![TrackSize::Flex(1.0)]),
            unbounded_width,
        ),
        (
            RenderGrid::new().with_columns(vec![
                TrackSize::Fixed(10.0),
                TrackSize::Intrinsic { flex: None },
            ]),
            unbounded_width,
        ),
    ] {
        assert!(
            try_lay_out(grid, [leaf("cell", 10.0, 10.0)], constraints).is_ok(),
            "{constraints:?}"
        );
    }
    // The intrinsic sizes measure an unbounded axis without refusing it: a flex column adds
    // nothing.
    let mut run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Flex(1.0), TrackSize::Fixed(10.0)]),
        [leaf("cell", 10.0, 10.0)],
        up_to(100.0, 100.0),
    );
    let id = run.id("grid");
    assert_eq!(run.max_intrinsic_width(id, f64::INFINITY), 10.0);

    // A fraction column does not flex: under an unbounded width it lays out 0 wide, a share of
    // no finite room.
    let run = lay_out(
        RenderGrid::new().with_columns(vec![TrackSize::Fraction(0.5), TrackSize::Fixed(10.0)]),
        [leaf("fraction", 10.0, 10.0), leaf("fixed", 10.0, 10.0)],
        BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0),
    );
    assert_eq!(
        placed(&run, "fraction"),
        (Offset::ZERO, Size::new(0.0, 10.0))
    );
    assert_eq!(placed(&run, "fixed").0, Offset::ZERO);
    assert_eq!(grid_size(&run), Size::new(10.0, 10.0));
}

#[test]
fn harness_grid_marks_what_a_change_of_its_configuration_needs() {
    type Change = fn(RenderGrid) -> RenderGrid;
    let layout = RenderUpdateImpact::LAYOUT;
    let none = RenderUpdateImpact::NONE;
    let changes: [(&str, Change, RenderUpdateImpact); 14] = [
        (
            "columns",
            |grid| grid.with_columns([TrackSize::Fixed(10.0)]),
            layout,
        ),
        (
            "rows",
            |grid| grid.with_rows([TrackSize::Fixed(10.0)]),
            layout,
        ),
        (
            "the implicit track",
            |grid| grid.with_implicit_track(TrackSize::Flex(1.0)),
            layout,
        ),
        ("the column gap", |grid| grid.with_column_gap(4.0), layout),
        ("the row gap", |grid| grid.with_row_gap(4.0), layout),
        (
            "the alignment",
            |grid| grid.with_alignment(AlignmentGeometry::Absolute(Alignment::CENTER)),
            layout,
        ),
        (
            "the text direction",
            |grid| grid.with_text_direction(TextDirection::Rtl),
            layout,
        ),
        // It cuts the picture, by a layer of its own, and what assistive technology is told.
        (
            "the clip",
            |grid| grid.with_clip_behavior(Clip::None),
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS,
        ),
        // A gap that is negative or not finite is none.
        (
            "a column gap below 0",
            |grid| grid.with_column_gap(-4.0),
            none,
        ),
        ("a row gap below 0", |grid| grid.with_row_gap(-4.0), none),
        ("no column gap", |grid| grid.with_column_gap(f64::NAN), none),
        ("no row gap", |grid| grid.with_row_gap(f64::NAN), none),
        (
            "an endless column gap",
            |grid| grid.with_column_gap(f64::INFINITY),
            none,
        ),
        (
            "an endless row gap",
            |grid| grid.with_row_gap(f64::INFINITY),
            none,
        ),
    ];
    for (case, change, impact) in changes {
        let mut shown = Mounted::new(RenderGrid::new());
        assert_eq!(
            shown.update(&mut change(RenderGrid::new())),
            impact,
            "{case}"
        );
        assert_eq!(
            shown.update(&mut change(RenderGrid::new())),
            none,
            "{case} again"
        );
    }
}

#[test]
fn harness_grid_shares_the_height_of_a_spanning_child_among_its_rows() {
    // Two content rows of 10 and 20 and a fixed row of 15, 5 apart. `tall` spans the two content
    // rows in column 1 and is 60 tall: it needs 25 more than their 35, and each takes 12.5 (22.5
    // and 32.5).
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(10.0); 2])
            .with_rows(vec![
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: None },
                TrackSize::Fixed(15.0),
            ])
            .with_row_gap(5.0),
        [
            leaf("a", 10.0, 10.0).at(GridParentData::new().row(0).column(0)),
            leaf("b", 10.0, 20.0).at(GridParentData::new().row(1).column(0)),
            leaf("tall", 10.0, 60.0).at(GridParentData::new().column(1).row_span(2)),
            leaf("c", 10.0, 10.0).at(GridParentData::new().row(2).column(0)),
        ],
        up_to(400.0, 400.0),
    );
    for (label, at) in [
        ("a", Offset::new(0.0, 0.0)),
        ("b", Offset::new(0.0, 27.5)),
        ("tall", Offset::new(10.0, 0.0)),
        ("c", Offset::new(0.0, 65.0)),
    ] {
        assert_eq!(placed(&run, label).0, at, "{label}");
    }
    assert_eq!(grid_size(&run), Size::new(20.0, 80.0));
    let snapshot = run.node_snapshot(run.id("tall"));
    assert_eq!(snapshot.get::<u64>("parent.row_span"), Ok(2));
    assert!(
        snapshot.field("parent.column_span").is_none(),
        "a span of one is not reported"
    );

    // A row span past the declared rows adds content rows: `tall` over rows 1 and 2, past one
    // declared row of 10, needs 30 of two empty content rows, and each takes 15.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(10.0)])
            .with_rows(vec![TrackSize::Fixed(10.0)]),
        [
            leaf("tall", 10.0, 30.0).at(GridParentData::new().row(1).row_span(2)),
            leaf("after", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "tall").0, Offset::new(0.0, 10.0));
    assert_eq!(
        placed(&run, "after").0,
        Offset::ZERO,
        "the flowed child takes the free row 0"
    );
    assert_eq!(grid_size(&run), Size::new(10.0, 40.0));

    // A span over a fraction row reads the fraction of the room the gaps leave: half of 90 is
    // 45, so the 80-tall child over it, the gap and a content row needs 25 more, which the
    // content row takes.
    let run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(10.0)])
            .with_rows(vec![
                TrackSize::Fraction(0.5),
                TrackSize::Intrinsic { flex: None },
            ])
            .with_row_gap(10.0),
        [leaf("tall", 10.0, 80.0).at(GridParentData::new().row(0).row_span(2))],
        up_to(100.0, 100.0),
    );
    assert_eq!(grid_size(&run), Size::new(10.0, 80.0));
}

#[test]
fn harness_grid_refuses_tracks_and_gaps_past_the_largest_finite_length() {
    fn refused(result: Result<impl std::fmt::Debug, RenderError>, case: &str) {
        assert!(
            matches!(
                result,
                Err(RenderError::ContractViolation {
                    render_object: "RenderGrid",
                    ..
                })
            ),
            "{case}: {result:?}"
        );
    }
    use flui_rendering::storage::IntrinsicDimension;
    let three = || vec![TrackSize::Fixed(10.0); 3];
    // Each case with the intrinsic queries that reach its axis: the height of a grid resolves
    // its columns first, at the width asked about.
    for (case, grid, queries) in [
        (
            "a column gap of 1e308",
            RenderGrid::new()
                .with_columns(three())
                .with_column_gap(1e308),
            [
                (IntrinsicDimension::MaxWidth, f64::INFINITY),
                (IntrinsicDimension::MinHeight, 400.0),
                (IntrinsicDimension::MaxHeight, f64::INFINITY),
            ],
        ),
        (
            "two columns of f64::MAX",
            RenderGrid::new().with_columns(vec![TrackSize::Fixed(f64::MAX); 2]),
            [
                (IntrinsicDimension::MinWidth, f64::INFINITY),
                (IntrinsicDimension::MaxHeight, 400.0),
                (IntrinsicDimension::MinHeight, f64::INFINITY),
            ],
        ),
        (
            "a row gap of 1e308",
            RenderGrid::new().with_rows(three()).with_row_gap(1e308),
            [
                (IntrinsicDimension::MaxHeight, f64::INFINITY),
                (IntrinsicDimension::MinHeight, 400.0),
                (IntrinsicDimension::MaxHeight, 400.0),
            ],
        ),
        (
            "two rows of f64::MAX",
            RenderGrid::new().with_rows(vec![TrackSize::Fixed(f64::MAX); 2]),
            [
                (IntrinsicDimension::MinHeight, f64::INFINITY),
                (IntrinsicDimension::MaxHeight, 400.0),
                (IntrinsicDimension::MinHeight, 400.0),
            ],
        ),
    ] {
        let children = || [leaf("cell", 10.0, 10.0)];
        refused(
            try_lay_out(grid.clone(), children(), up_to(400.0, 400.0)),
            case,
        );
        // A query that fails marks the node, and a later query of it answers a stand-in: each
        // query runs on a tree of its own.
        let mut run = mount(grid.clone(), children(), up_to(400.0, 400.0));
        let id = run.id("grid");
        refused(
            run.owner_mut().box_dry_layout(id, up_to(400.0, 400.0)),
            case,
        );
        for (dimension, extent) in queries {
            let mut run = mount(grid.clone(), children(), up_to(400.0, 400.0));
            let id = run.id("grid");
            refused(
                run.owner_mut()
                    .box_intrinsic_dimension(id, dimension, extent),
                &format!("{case}: {dimension:?} at {extent}"),
            );
        }
    }
    // A sum that stays finite lays out, past the grid's edge.
    let mut run = lay_out(
        RenderGrid::new()
            .with_columns(three())
            .with_column_gap(1e307),
        [
            leaf("a", 10.0, 10.0),
            leaf("b", 10.0, 10.0),
            leaf("c", 10.0, 10.0),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "c").0, Offset::new(2e307 + 20.0, 0.0));
    assert_eq!(grid_size(&run), Size::new(400.0, 10.0));
    assert!(has_visual_overflow(&mut run));

    // A child aligned past a cell of 1e308 sits at the largest finite length, not at an
    // infinity, and so does its baseline, 1e300 below its top; a NaN alignment leaves it at its
    // cell's start.
    let mut run = lay_out(
        RenderGrid::new()
            .with_columns(vec![TrackSize::Fixed(1e308), TrackSize::Fixed(10.0)])
            .with_rows(vec![TrackSize::Fixed(10.0), TrackSize::Fixed(1e308)]),
        [
            leaf("right", 10.0, 10.0).at(GridParentData::new()
                .row(0)
                .column(0)
                .alignment(AlignmentGeometry::Absolute(Alignment::new(3.0, -1.0)))),
            leaf("nan", 10.0, 10.0).at(GridParentData::new().row(0).column(1).alignment(
                AlignmentGeometry::Absolute(Alignment::new(f64::NAN, f64::NAN)),
            )),
            node(
                "low",
                box_node(Mounted::new(RenderBaseline::new(
                    TextBaseline::Alphabetic,
                    1e300,
                )))
                .child(box_node(paragraph("low"))),
            )
            .at(GridParentData::new()
                .row(1)
                .column(1)
                .alignment(AlignmentGeometry::Absolute(Alignment::new(-1.0, 3.0)))),
        ],
        up_to(400.0, 400.0),
    );
    assert_eq!(placed(&run, "right").0, Offset::new(f64::MAX, 0.0));
    assert_eq!(placed(&run, "nan").0, Offset::new(1e308, 0.0));
    assert_eq!(placed(&run, "low").0, Offset::new(1e308, f64::MAX));
    let id = run.id("grid");
    for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
        let actual = run.baseline(id, kind);
        assert_eq!(actual, Some(f64::MAX), "{kind:?}");
        assert_eq!(
            run.dry_baseline(id, up_to(400.0, 400.0), kind),
            Some(f64::MAX),
            "{kind:?}"
        );
    }
}

#[test]
fn harness_grid_describes_its_tracks_alignment_and_direction() {
    use flui_foundation::inspect::{OwnedValue, Variant};
    let columns = vec![TrackSize::Fixed(30.0), TrackSize::Flex(1.0)];
    let rows = vec![TrackSize::min(
        TrackSize::Fixed(40.0),
        TrackSize::Intrinsic { flex: None },
    )];
    let run = lay_out(
        RenderGrid::new()
            .with_columns(columns.clone())
            .with_rows(rows.clone())
            .with_implicit_track(TrackSize::Fixed(5.0))
            .with_column_gap(4.0)
            .with_row_gap(6.0)
            .with_alignment(AlignmentGeometry::Absolute(Alignment::CENTER))
            .with_text_direction(TextDirection::Rtl)
            .with_clip_behavior(Clip::None),
        [
            leaf("cell", 10.0, 10.0).at(GridParentData::new()
                .column_span(2)
                .row_span(3)
                .alignment(AlignmentGeometry::Absolute(Alignment::new(0.5, -1.0)))),
            leaf("directional", 10.0, 10.0).at(GridParentData::new().row(3).alignment(
                AlignmentGeometry::Directional(AlignmentDirectional::TOP_END),
            )),
        ],
        up_to(400.0, 400.0),
    );
    let grid = run.node_snapshot(run.id("grid"));
    let value = |name: &str| grid.field(name).map(|field| field.value.clone());
    assert_eq!(grid.get::<u64>("columns"), Ok(2));
    assert_eq!(grid.get::<u64>("rows"), Ok(1));
    assert_eq!(
        value("column_tracks"),
        Some(OwnedValue::Debug(format!("{columns:?}")))
    );
    assert_eq!(
        value("row_tracks"),
        Some(OwnedValue::Debug(format!("{rows:?}")))
    );
    assert_eq!(
        value("implicit_track"),
        Some(OwnedValue::Debug(format!("{:?}", TrackSize::Fixed(5.0))))
    );
    assert_eq!(grid.get::<f64>("column_gap"), Ok(4.0));
    assert_eq!(grid.get::<f64>("row_gap"), Ok(6.0));
    assert_eq!(grid.get::<Offset>("alignment"), Ok(Offset::ZERO));
    assert!(grid.field("alignment_directional").is_none());
    assert_eq!(
        grid.get::<Variant<'_>>("text_direction")
            .map(|direction| direction.name),
        Ok("Rtl")
    );
    assert_eq!(
        grid.get::<Variant<'_>>("clip_behavior")
            .map(|clip| clip.name),
        Ok("None")
    );

    // A cell reports the spans and the alignment its parent data names; a directional one is
    // reported with `x` standing for its start component.
    let cell = run.node_snapshot(run.id("cell"));
    assert_eq!(cell.get::<u64>("parent.column_span"), Ok(2));
    assert_eq!(cell.get::<u64>("parent.row_span"), Ok(3));
    assert_eq!(
        cell.get::<Offset>("parent.alignment"),
        Ok(Offset::new(0.5, -1.0))
    );
    assert!(cell.field("parent.alignment_directional").is_none());
    let directional = run.node_snapshot(run.id("directional"));
    assert_eq!(
        directional.get::<Offset>("parent.alignment_directional"),
        Ok(Offset::new(1.0, -1.0))
    );
    assert!(directional.field("parent.alignment").is_none());

    // The default alignment is directional, at the top start; a directional one reports its
    // start as `x` and its `y` as `y`.
    for (alignment, reported) in [
        (None, Offset::new(-1.0, -1.0)),
        (Some(AlignmentDirectional::TOP_END), Offset::new(1.0, -1.0)),
    ] {
        let mut grid = RenderGrid::new();
        if let Some(alignment) = alignment {
            grid = grid.with_alignment(AlignmentGeometry::Directional(alignment));
        }
        let run = lay_out(grid, [leaf("cell", 10.0, 10.0)], up_to(400.0, 400.0));
        let grid = run.node_snapshot(run.id("grid"));
        assert_eq!(grid.get::<Offset>("alignment_directional"), Ok(reported));
        assert!(grid.field("alignment").is_none());
    }
}

/// Laying out and dry-querying a `RenderGrid` within its inline `SmallVec`
/// budget (`<= 8` tracks per axis, `<= 16` cells, including named cells,
/// spanning content cells, flex tracks, and baselines) allocates zero heap
/// blocks, and spilling past `INLINE_TRACKS` / `INLINE_CELLS` keeps dry and
/// intrinsic queries equal to live layout.
#[test]
fn harness_grid_perform_layout_and_dry_queries_allocate_nothing_within_inline_budget() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
    assert!(
        CountingAllocator::is_installed(),
        "render_object_harness must install CountingAllocator"
    );

    let meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
    let last_layout = std::rc::Rc::clone(&meter.layout);
    let last_dry_layout = std::rc::Rc::clone(&meter.dry_layout);
    let last_dry_baseline = std::rc::Rc::clone(&meter.dry_baseline);

    let grid = RenderGrid::new()
        .with_columns(vec![
            TrackSize::Fixed(40.0),
            TrackSize::Intrinsic { flex: None },
            TrackSize::Intrinsic { flex: Some(1.0) },
            TrackSize::Flex(2.0),
        ])
        .with_rows(vec![
            TrackSize::Intrinsic { flex: None },
            TrackSize::Fixed(28.0),
            TrackSize::Intrinsic { flex: Some(1.0) },
        ])
        .with_column_gap(6.0)
        .with_row_gap(4.0);

    let mut grid_tree = box_node(Mounted::new(grid)).label("grid");
    for i in 0..8_usize {
        grid_tree = grid_tree.child(
            box_node(RenderTestBox::new(
                16.0 + (i as f64) * 3.0,
                32.0 + (i as f64) * 4.0,
                12.0,
                18.0,
            ))
            .label(["g0", "g1", "g2", "g3", "g4", "g5", "g6", "g7"][i]),
        );
    }

    let probe = box_node(meter).label("probe").child(grid_tree);

    let mut run = RenderTester::mount(probe)
        .with_constraints(BoxConstraints::new(0.0, 320.0, 0.0, 200.0))
        .run_mount();
    // Name an explicit cell and a 2-column spanning cell so `named`, `open`, and `spanning` all run.
    for (label, pd) in [
        ("g0", GridParentData::new().column(0).row(0)),
        ("g1", GridParentData::new().column(1).row(0).column_span(2)),
        ("g5", GridParentData::new().row(2).column_span(3)),
    ] {
        let id = run.id(label);
        let _ = run.owner_mut().update_parent_data(id, |slot| {
            slot.set(Box::new(pd));
            RenderUpdateImpact::LAYOUT
        });
    }
    run.relayout();

    let probe_id = run.id("probe");
    let grid_id = run.id("grid");
    // Warm `PipelineOwner`'s per-node dry/intrinsic `FxHashMap` buckets across multiple widths
    // so child intrinsic-height maps pre-size their buckets before the measured passes.
    for warm_w in [280.0, 310.0, 340.0, 370.0] {
        let warm_c = BoxConstraints::new(90.0, warm_w, 70.0, 210.0);
        let _ = run.dry_layout(probe_id, warm_c);
        let _ = run.dry_baseline(probe_id, warm_c, TextBaseline::Alphabetic);
        let _ = run.min_intrinsic_height(grid_id, warm_w);
        let _ = run.max_intrinsic_height(grid_id, warm_w);
    }
    let _ = run.min_intrinsic_width(grid_id, f64::INFINITY);
    let _ = run.max_intrinsic_width(grid_id, f64::INFINITY);

    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::new(100.0, 360.0, 80.0, 220.0)));
    for label in [
        "g0", "g1", "g2", "g3", "g4", "g5", "g6", "g7", "grid", "probe",
    ] {
        let id = run.id(label);
        run.owner_mut().mark_needs_layout(id);
    }
    run.relayout();
    assert_eq!(
        last_layout.get().allocations,
        0,
        "RenderGrid perform_layout within inline budget must allocate 0 heap blocks, got {:?}",
        last_layout.get()
    );
    assert_eq!(last_layout.get().allocated_bytes, 0);

    let c2 = BoxConstraints::new(110.0, 380.0, 85.0, 230.0);
    let dry_sz = run.dry_layout(probe_id, c2);
    let _ = run.dry_baseline(probe_id, c2, TextBaseline::Alphabetic);
    // `g0`, `g1`, and `g5` carry `Some(Box<GridParentData>)`, which `QueryWalk::child_parent_data`
    // clones once per query miss (`3` allocations); `RenderGrid` and `query.rs` add `0` container
    // allocations on top of those 3 parent-data clones, and `0` total on a cache hit or on an
    // unseeded flow grid below.
    assert_eq!(
        last_dry_layout.get().allocations,
        3,
        "RenderGrid dry_layout with 3 explicit GridParentData slots must add 0 container allocations beyond 3 parent-data clones, got {:?}",
        last_dry_layout.get()
    );
    assert_eq!(
        last_dry_baseline.get().allocations,
        3,
        "RenderGrid dry_baseline with 3 explicit GridParentData slots must add 0 container allocations beyond 3 parent-data clones, got {:?}",
        last_dry_baseline.get()
    );
    assert_eq!(dry_sz, run.dry_layout(grid_id, c2));
    // Cache hit at `c2` allocates 0 heap blocks (`query.rs` checks the cache before reading children).
    let before_hit = HeapCounts::now();
    let _ = run.dry_layout(probe_id, c2);
    assert_eq!(HeapCounts::now().since(before_hit).allocations, 0);

    // On an 8-child flow grid with default (`None`) parent data, `dry_layout` and `dry_baseline`
    // allocate 0 heap blocks (`0` bytes) end-to-end even on a cache miss!
    let flow_meter = flui_rendering::testing::BoxLayoutHeapMeter::default();
    let flow_dry_layout = std::rc::Rc::clone(&flow_meter.dry_layout);
    let flow_dry_baseline = std::rc::Rc::clone(&flow_meter.dry_baseline);
    let mut flow_grid = box_node(Mounted::new(
        RenderGrid::new()
            .with_columns(vec![
                TrackSize::Intrinsic { flex: None },
                TrackSize::Intrinsic { flex: Some(1.0) },
                TrackSize::Flex(1.0),
                TrackSize::Fixed(30.0),
            ])
            .with_column_gap(4.0)
            .with_row_gap(4.0),
    ))
    .label("flow_grid");
    for i in 0..8_usize {
        flow_grid = flow_grid.child(box_node(RenderTestBox::new(
            12.0 + (i as f64) * 2.0,
            24.0 + (i as f64) * 3.0,
            10.0,
            16.0,
        )));
    }
    let mut flow_run =
        RenderTester::mount(box_node(flow_meter).label("flow_probe").child(flow_grid))
            .with_constraints(BoxConstraints::new(0.0, 300.0, 0.0, 180.0))
            .run_layout();
    let flow_probe_id = flow_run.id("flow_probe");
    let flow_grid_id = flow_run.id("flow_grid");
    for warm_w in [260.0, 290.0, 320.0, 350.0] {
        let wc = BoxConstraints::new(80.0, warm_w, 60.0, 200.0);
        let _ = flow_run.dry_layout(flow_probe_id, wc);
        let _ = flow_run.dry_baseline(flow_probe_id, wc, TextBaseline::Alphabetic);
        let _ = flow_run.min_intrinsic_height(flow_grid_id, warm_w);
        let _ = flow_run.max_intrinsic_height(flow_grid_id, warm_w);
        let _ = flow_run.min_intrinsic_width(flow_grid_id, warm_w);
        let _ = flow_run.max_intrinsic_width(flow_grid_id, warm_w);
    }
    let fc = BoxConstraints::new(95.0, 335.0, 75.0, 210.0);
    let _ = flow_run.dry_layout(flow_probe_id, fc);
    let _ = flow_run.dry_baseline(flow_probe_id, fc, TextBaseline::Alphabetic);
    assert_eq!(
        flow_dry_layout.get().allocations,
        0,
        "8-child flow RenderGrid dry_layout miss must allocate 0 heap blocks, got {:?}",
        flow_dry_layout.get()
    );
    assert_eq!(
        flow_dry_baseline.get().allocations,
        0,
        "8-child flow RenderGrid dry_baseline miss must allocate 0 heap blocks, got {:?}",
        flow_dry_baseline.get()
    );

    let before = HeapCounts::now();
    let _ = flow_run.min_intrinsic_width(flow_grid_id, 250.0);
    let min_w_counts = HeapCounts::now().since(before);
    assert_eq!(
        min_w_counts.allocations, 0,
        "flow min_intrinsic_width allocs: {min_w_counts:?}"
    );

    let before = HeapCounts::now();
    let _ = flow_run.max_intrinsic_width(flow_grid_id, 250.0);
    let max_w_counts = HeapCounts::now().since(before);
    assert_eq!(
        max_w_counts.allocations, 0,
        "flow max_intrinsic_width allocs: {max_w_counts:?}"
    );

    let before = HeapCounts::now();
    let _ = flow_run.min_intrinsic_height(flow_grid_id, 335.0);
    let min_h_counts = HeapCounts::now().since(before);
    assert_eq!(
        min_h_counts.allocations, 0,
        "flow min_intrinsic_height allocs: {min_h_counts:?}"
    );

    let before = HeapCounts::now();
    let _ = flow_run.max_intrinsic_height(flow_grid_id, 335.0);
    let max_h_counts = HeapCounts::now().since(before);
    assert_eq!(
        max_h_counts.allocations, 0,
        "flow max_intrinsic_height allocs: {max_h_counts:?}"
    );

    // And on `grid_id` with 3 explicit `GridParentData` boxes, intrinsic misses allocate only
    // those 3 `Box<GridParentData>` clones (`0` container allocations in `RenderGrid` or `query.rs`).
    let before = HeapCounts::now();
    let _ = run.min_intrinsic_width(grid_id, 250.0);
    assert_eq!(HeapCounts::now().since(before).allocations, 3);
    // Repeated query is a cache hit -> 0 allocations.
    let before = HeapCounts::now();
    let _ = run.min_intrinsic_width(grid_id, 250.0);
    assert_eq!(HeapCounts::now().since(before).allocations, 0);

    // Spilling past `INLINE_TRACKS` (`10` columns) and `INLINE_CELLS` (`20` cells, `> 8`
    // `INLINE_QUERY_CHILDREN`) preserves exact parity between `perform_layout`, `dry_layout`,
    // `dry_baseline`, and intrinsic queries.
    let spill_cols: Vec<TrackSize> = (0..10)
        .map(|c| {
            if c % 3 == 0 {
                TrackSize::Intrinsic { flex: None }
            } else if c % 3 == 1 {
                TrackSize::Fixed(24.0)
            } else {
                TrackSize::Intrinsic { flex: Some(1.0) }
            }
        })
        .collect();
    let mut spill_grid = box_node(Mounted::new(
        RenderGrid::new()
            .with_columns(spill_cols)
            .with_column_gap(2.0)
            .with_row_gap(3.0),
    ))
    .label("spill_grid");
    for i in 0..20_usize {
        if i == 0 {
            spill_grid = spill_grid.child(box_node(paragraph("baseline")));
        } else {
            spill_grid = spill_grid.child(box_node(RenderTestBox::new(
                10.0 + (i % 5) as f64 * 4.0,
                18.0 + (i % 5) as f64 * 4.0,
                12.0,
                16.0,
            )));
        }
    }
    let spill_c = BoxConstraints::new(0.0, 500.0, 0.0, 600.0);
    let mut spill_run = RenderTester::mount(spill_grid)
        .with_constraints(spill_c)
        .run_layout();
    let spill_id = spill_run.id("spill_grid");
    let live_spill_size = spill_run.box_geometry(spill_id);
    assert_eq!(spill_run.dry_layout(spill_id, spill_c), live_spill_size);
    let live_spill_base = spill_run.baseline(spill_id, TextBaseline::Alphabetic);
    assert!(live_spill_base.is_some());
    assert_eq!(
        spill_run.dry_baseline(spill_id, spill_c, TextBaseline::Alphabetic),
        live_spill_base
    );
    assert_eq!(
        spill_run.max_intrinsic_height(spill_id, live_spill_size.width),
        live_spill_size.height
    );
}

#[test]
fn harness_grid_large_row_sweep_preserves_child_order_overlap_and_scales_across_mixed_flow() {
    // Above `INLINE_CELLS` (`16`), an overlap placed on a higher row (`row = 50`, children `0`
    // and `18`) must still be reported ahead of a lower-row overlap (`row = 2`, children `1`
    // and `20`), because child `18` comes before child `20`.
    let mut conflict_cells = Vec::new();
    conflict_cells.push(leaf("c0", 10.0, 10.0).at(GridParentData::new().row(50).column(3)));
    conflict_cells
        .push(leaf("c1", 20.0, 10.0).at(GridParentData::new().row(2).column(0).column_span(2)));
    for idx in 2..18_usize {
        let label: &'static str = Box::leak(format!("ok_{idx}").into_boxed_str());
        conflict_cells
            .push(leaf(label, 10.0, 10.0).at(GridParentData::new().row(10 + idx).column(0)));
    }
    conflict_cells.push(leaf("c18", 10.0, 10.0).at(GridParentData::new().row(50).column(3)));
    conflict_cells.push(leaf("c19", 10.0, 10.0).at(GridParentData::new().row(40).column(0)));
    conflict_cells.push(leaf("c20", 10.0, 10.0).at(GridParentData::new().row(2).column(1)));

    let columns = || RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 4]);
    let refused = try_lay_out(columns(), conflict_cells, up_to(400.0, 2000.0));
    assert!(
        matches!(
            refused,
            Err(RenderError::OverlappingChildren {
                render_object: "RenderGrid",
                first: 0,
                second: 18,
            })
        ),
        "child-order conflict precedence must hold past INLINE_CELLS: {refused:?}"
    );

    // Mixed 400-cell grid (10 columns x 40 rows): 200 explicit multi-row/single-row cells
    // authored in reverse row order interleaved with 200 auto-flowed cells (including 2-row spans).
    let ten_cols = RenderGrid::new().with_columns(vec![TrackSize::Fixed(10.0); 10]);
    let mut mixed = Vec::new();
    for r in (0..40_usize).rev().step_by(2) {
        for c in (0..10_usize).step_by(2) {
            let label: &'static str = Box::leak(format!("named_{r}_{c}").into_boxed_str());
            mixed.push(
                leaf(label, 10.0, 20.0).at(GridParentData::new().row(r).column(c).row_span(2)),
            );
        }
    }
    for i in 0..100_usize {
        let label: &'static str = Box::leak(format!("flow_{i}").into_boxed_str());
        if i % 2 == 0 {
            mixed.push(leaf(label, 10.0, 20.0).at(GridParentData::new().row_span(2)));
        } else {
            mixed.push(leaf(label, 10.0, 10.0));
        }
    }
    let run = lay_out(ten_cols, mixed, up_to(200.0, 2000.0));
    let size = run.box_geometry(run.id("grid"));
    assert_eq!(size.width, 100.0);
    assert!(size.height >= 400.0);
}
