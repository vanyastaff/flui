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

use std::collections::HashMap;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{
    GridParentData, MAX_GRID_TRACKS, RenderColoredBox, RenderGrid, RenderParagraph, RenderTable,
    TrackSize,
};
use flui_painting::paint::Clip;
use flui_painting::typography::TextSpan;
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};
use flui_rendering::{
    RenderError, RenderUpdateImpact,
    constraints::BoxConstraints,
    testing::{
        BoxQueryRun, LayoutRun, Probe, RenderTester, TreeNode, box_node, edit_render_object,
    },
    traits::{RenderBox, TextBaseline},
};

use super::RenderTestBox;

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
    let mut tree = box_node(grid).label("grid");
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
    edit_render_object::<RenderGrid, _>(run.owner_mut(), id, |grid| grid.has_visual_overflow())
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

pub(super) fn harness_grid_places_a_child_at_the_cell_its_parent_data_names() {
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
                .alignment(Alignment::new(3.0, -1.0).into())),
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

pub(super) fn harness_grid_shares_free_space_among_fraction_tracks() {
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
}

pub(super) fn harness_grid_sizes_a_content_track_to_its_widest_child() {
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
    // cells, at both widths.
    for max_width in [400.0, 100.0] {
        let finite = || {
            children()
                .into_iter()
                .filter(|child| child.label != "unbounded")
        };
        let grid = lay_out(grid(), finite(), up_to(max_width, 400.0));
        let mut table = box_node(RenderTable::new(2).with_column_widths(HashMap::from([
            (0, TrackSize::Intrinsic { flex: None }),
            (1, TrackSize::Fixed(50.0)),
        ])));
        for child in finite() {
            table = table.child(child.node);
        }
        let table = RenderTester::mount(table)
            .with_constraints(up_to(max_width, 400.0))
            .run_layout();
        for label in ["a", "b", "c", "d", "f"] {
            assert_eq!(
                placed(&grid, label).0.dx,
                table.offset(table.id(label)).dx,
                "{label} at {max_width}"
            );
        }
    }
}

pub(super) fn harness_grid_shares_the_width_of_a_spanning_child_among_its_tracks() {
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
}

pub(super) fn harness_grid_sizes_rows_after_columns() {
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
                .alignment(Alignment::CENTER.into())),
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

pub(super) fn harness_grid_places_unplaced_children_in_row_order() {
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
}

pub(super) fn harness_grid_refuses_overlapping_explicit_cells() {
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
            Err(RenderError::ContractViolation {
                render_object: "RenderGrid",
                ..
            })
        ),
        "{refused:?}"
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

pub(super) fn harness_grid_refuses_a_cell_past_its_track_limit() {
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

pub(super) fn harness_grid_intrinsics_match_its_layout() {
    // Two content columns 8 apart, rows 4 apart, holding boxes whose widest and narrowest
    // widths differ, a child that spans both and two paragraphs, which give the grid a
    // baseline.
    let tree = || {
        [
            node("a", box_node(RenderTestBox::new(20.0, 50.0, 10.0, 10.0))),
            node("b", box_node(RenderTestBox::new(30.0, 40.0, 12.0, 12.0))),
            node("span", box_node(RenderTestBox::new(60.0, 120.0, 6.0, 6.0)))
                .at(GridParentData::new().row(1).column_span(2)),
            node("upper", box_node(paragraph("upper"))).at(GridParentData::new()
                .row(2)
                .column(1)
                .alignment(Alignment::BOTTOM_RIGHT.into())),
            node("lower", box_node(paragraph("lower words"))).at(GridParentData::new().row(3)),
        ]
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
            let actual = edit_render_object::<RenderGrid, _>(run.owner_mut(), id, |grid| {
                grid.compute_distance_to_actual_baseline(kind)
                    .expect("BUG: a laid-out grid answers its baseline")
            });
            assert!(actual.is_some(), "{kind:?} under {constraints:?}");
            assert!(
                actual.is_some_and(|line| line < placed(&run, "lower").0.dy),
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
}

pub(super) fn harness_grid_mirrors_its_columns_in_rtl() {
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
            leaf("end", 10.0, 10.0).at(GridParentData::new()
                .row(3)
                .alignment(AlignmentDirectional::TOP_END.into())),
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

pub(super) fn harness_grid_of_fraction_tracks_under_an_unbounded_axis_is_a_layout_error() {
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
}

pub(super) fn harness_grid_setters_report_what_they_change() {
    let mut grid = RenderGrid::new();
    let layout = RenderUpdateImpact::LAYOUT;
    let none = RenderUpdateImpact::NONE;
    let fixed = || vec![TrackSize::Fixed(10.0)];
    let content = TrackSize::Intrinsic { flex: None };
    for (case, first, again) in [
        (
            "columns",
            grid.set_columns(fixed()),
            grid.set_columns(fixed()),
        ),
        ("rows", grid.set_rows(fixed()), grid.set_rows(fixed())),
        (
            "the implicit track",
            grid.set_implicit_track(TrackSize::Flex(1.0)),
            grid.set_implicit_track(TrackSize::Flex(1.0)),
        ),
        (
            "the column gap",
            grid.set_column_gap(4.0),
            grid.set_column_gap(4.0),
        ),
        ("the row gap", grid.set_row_gap(4.0), grid.set_row_gap(4.0)),
        (
            "the alignment",
            grid.set_alignment(Alignment::CENTER.into()),
            grid.set_alignment(Alignment::CENTER.into()),
        ),
        (
            "the text direction",
            grid.set_text_direction(TextDirection::Rtl),
            grid.set_text_direction(TextDirection::Rtl),
        ),
    ] {
        assert_eq!((first, again), (layout, none), "{case}");
    }
    assert_eq!(
        grid.set_implicit_track(content),
        layout,
        "back to content tracks"
    );
    assert_eq!(
        (
            grid.set_clip_behavior(Clip::None),
            grid.set_clip_behavior(Clip::None)
        ),
        (
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
            none
        ),
        "the clip bounds paint and the children's semantics"
    );
    // A gap that is negative or not finite is zero: no change from a gap of zero.
    let mut gapless = RenderGrid::new();
    for gap in [-4.0, f64::NAN, f64::INFINITY] {
        assert_eq!(gapless.set_column_gap(gap), none, "a column gap of {gap}");
        assert_eq!(gapless.set_row_gap(gap), none, "a row gap of {gap}");
    }
}
