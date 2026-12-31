//! `Grid` and `GridCell` mounted as an application mounts them: a cell's parent data reaches the
//! grid and a change of it moves the child, a change of the grid's configuration reaches its
//! render object, the columns follow the ambient direction, and the children are read in their
//! order whatever cells they name. The layout is pinned by the `harness_grid_*` rows of
//! `flui-objects`.

use crate::common::boxes_under_fixture;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{RenderGrid, TrackSize};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, AlignmentDirectional};
use flui_protocol::audit::AuditRule;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::tree::nodes_below_window;
use flui_view::ViewExt;
use flui_widgets::{Directionality, Grid, GridCell, SizedBox, Text};

/// Two columns of 30 and 50 over a 10×10 box, a 20×10 box spanning both in row 1 at the cell's
/// end, and a 10×10 box in column 1 of row 2 at `column`. No gaps.
fn grid(column: usize) -> Grid {
    Grid::new(vec![
        SizedBox::new(10.0, 10.0).boxed(),
        GridCell::new(SizedBox::new(20.0, 10.0))
            .row(1)
            .column_span(2)
            .alignment(AlignmentDirectional::TOP_END)
            .boxed(),
        GridCell::new(SizedBox::new(10.0, 10.0))
            .row(2)
            .column(column)
            .boxed(),
    ])
    .columns(vec![TrackSize::Fixed(30.0), TrackSize::Fixed(50.0)])
}

/// The offsets of the grid's children, in child order.
fn offsets(t: &mut Tester) -> Vec<Offset> {
    boxes_under_fixture(t)
        .into_iter()
        .map(|child| child.offset)
        .collect()
}

fn grid_size(t: &mut Tester) -> Size {
    t.frame()
        .only::<Mounted<RenderGrid>>()
        .expect("one grid")
        .size
        .expect("laid out")
}

/// How many rectangular clip layers the frame presented.
fn clip_layers(t: &mut Tester) -> usize {
    t.frame()
        .layers()
        .kinds()
        .filter(|kind| *kind == "ClipRect")
        .count()
}

#[test]
fn a_grid_cell_places_its_child_and_moves_it_when_it_changes() {
    let space = Size::new(200.0, 200.0);
    let mut t = Tester::mount(Constrain::loose(space).child(grid(1).gap(10.0)));
    assert_eq!(grid_size(&mut t), Size::new(90.0, 50.0));
    assert_eq!(
        offsets(&mut t),
        [
            Offset::new(0.0, 0.0),
            Offset::new(70.0, 20.0),
            Offset::new(40.0, 40.0)
        ]
    );

    t.replace_root(Constrain::loose(space).child(grid(0).gap(10.0)));
    assert_eq!(
        offsets(&mut t)[2],
        Offset::new(0.0, 40.0),
        "the changed cell relays the grid out"
    );
    t.finish();
}

#[test]
fn a_grid_updates_its_render_object_when_its_configuration_changes() {
    let space = Size::new(200.0, 200.0);
    let children = || {
        vec![
            SizedBox::new(10.0, 10.0).boxed(),
            GridCell::new(SizedBox::new(10.0, 10.0))
                .column(2)
                .row(1)
                .boxed(),
        ]
    };
    let mounted =
        |direction, grid: Grid| Constrain::loose(space).child(Directionality::new(direction, grid));
    let mut t = Tester::mount(mounted(
        TextDirection::Ltr,
        Grid::new(children()).columns(vec![TrackSize::Fixed(30.0), TrackSize::Fixed(50.0)]),
    ));
    assert_eq!(
        offsets(&mut t),
        [Offset::new(0.0, 0.0), Offset::new(80.0, 10.0)]
    );

    // Columns of 40, 60 and an implicit 30, 5 apart; rows of 20 and an implicit 30, 7 apart;
    // each child at the bottom right of its cell.
    let changed = || {
        Grid::new(children())
            .columns(vec![TrackSize::Fixed(40.0), TrackSize::Fixed(60.0)])
            .rows(vec![TrackSize::Fixed(20.0)])
            .implicit_track(TrackSize::Fixed(30.0))
            .column_gap(5.0)
            .row_gap(7.0)
            .alignment(Alignment::BOTTOM_RIGHT)
    };
    t.replace_root(mounted(TextDirection::Ltr, changed()));
    assert_eq!(grid_size(&mut t), Size::new(140.0, 57.0));
    assert_eq!(
        offsets(&mut t),
        [Offset::new(30.0, 10.0), Offset::new(130.0, 47.0)]
    );

    t.replace_root(mounted(TextDirection::Rtl, changed()));
    assert_eq!(
        offsets(&mut t),
        [Offset::new(130.0, 10.0), Offset::new(20.0, 47.0)],
        "column 0 moves to the right edge"
    );

    // Columns wider than the room: the grid clips them until its clip is `Clip::None`.
    let overflowing = |clip| {
        Grid::new(children())
            .columns(vec![TrackSize::Fixed(150.0), TrackSize::Fixed(100.0)])
            .clip_behavior(clip)
    };
    t.replace_root(mounted(TextDirection::Ltr, overflowing(Clip::HardEdge)));
    let clipped = clip_layers(&mut t);
    t.replace_root(mounted(TextDirection::Ltr, overflowing(Clip::None)));
    assert_eq!(clip_layers(&mut t) + 1, clipped);
    t.expect_finding(
        AuditRule::ContentOverflow,
        "the last grid overflows on purpose",
    );
    t.finish();
}

#[test]
fn a_grid_puts_column_zero_at_the_start_edge_of_the_ambient_direction() {
    let mut t = Tester::mount(Constrain::loose(Size::new(200.0, 200.0)).child(
        Directionality::new(TextDirection::Rtl, grid(1).column_gap(10.0).row_gap(5.0)),
    ));
    assert_eq!(
        offsets(&mut t),
        [
            Offset::new(80.0, 0.0),
            Offset::new(0.0, 15.0),
            Offset::new(40.0, 30.0)
        ],
        "column 0 is the rightmost, and a cell's end is its left edge"
    );
    t.finish();
}

#[test]
fn a_grid_reads_its_children_in_their_order() {
    // The cells run against the child order: the first child sits last on screen.
    let mut t = Tester::mount(
        Constrain::loose(Size::new(400.0, 400.0)).child(
            Grid::new(vec![
                GridCell::new(Text::new("first")).row(1).column(1).boxed(),
                GridCell::new(Text::new("second")).row(0).column(1).boxed(),
                GridCell::new(Text::new("third"))
                    .row(0)
                    .column(0)
                    .alignment(Alignment::CENTER)
                    .boxed(),
            ])
            .gap(4.0),
        ),
    );
    let tree = t.snapshot();
    let names: Vec<&str> = nodes_below_window(&tree)
        .into_iter()
        .filter_map(|node| node.name.as_deref())
        .collect();
    assert_eq!(names, ["first", "second", "third"]);
    t.finish();
}

#[test]
fn a_grid_cell_spans_rows_and_an_equal_cell_lays_nothing_out() {
    // Two columns of 10, rows 5 apart. `tall` names column 1 and spans rows 0 and 1; it is 35
    // tall, 10 more than the two rows of 10 and their gap, so each row takes 5. The other
    // boxes flow around it into column 0 of rows 0, 1 and 2.
    let view = || {
        Constrain::loose(Size::new(200.0, 200.0)).child(
            Grid::new(vec![
                GridCell::new(SizedBox::new(10.0, 35.0))
                    .column(1)
                    .row_span(2)
                    .boxed(),
                SizedBox::new(10.0, 10.0).boxed(),
                SizedBox::new(10.0, 10.0).boxed(),
                SizedBox::new(10.0, 10.0).boxed(),
            ])
            .columns(vec![TrackSize::Fixed(10.0); 2])
            .row_gap(5.0),
        )
    };
    let mut t = Tester::mount(view());
    assert_eq!(
        offsets(&mut t),
        [
            Offset::new(10.0, 0.0),
            Offset::new(0.0, 0.0),
            Offset::new(0.0, 20.0),
            Offset::new(0.0, 40.0)
        ]
    );
    assert_eq!(grid_size(&mut t), Size::new(20.0, 50.0));

    // The same tree again: every cell's parent data is unchanged, so nothing is laid out.
    t.replace_root(view());
    assert_eq!(t.frame().report().pipeline.nodes_laid_out, 0);
    t.finish();
}
