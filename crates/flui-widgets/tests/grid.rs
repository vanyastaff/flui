//! `Grid` and `GridCell` mounted as an application mounts them: a cell's parent data reaches the
//! grid and a change of it moves the child, the columns follow the ambient direction, and the
//! children are read in their order whatever cells they name. The layout is pinned by the
//! `harness_grid_*` rows of `flui-objects`.

use crate::common::boxes_under_fixture;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{RenderGrid, TrackSize};
use flui_painting::{Alignment, AlignmentDirectional};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::tree::nodes_below_window;
use flui_view::ViewExt;
use flui_widgets::{Directionality, Grid, GridCell, SizedBox, Text};

/// Two columns of 30 and 50, 10 apart, over a 10×10 box, a 20×10 box spanning both in row 1 at
/// the cell's end, and a 10×10 box in column 1 of row 2 at `column`.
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
    .column_gap(10.0)
}

/// The offsets of the grid's children, in child order.
fn offsets(t: &mut Tester) -> Vec<Offset> {
    boxes_under_fixture(t)
        .into_iter()
        .map(|child| child.offset)
        .collect()
}

#[test]
fn a_grid_cell_places_its_child_and_moves_it_when_it_changes() {
    let space = Size::new(200.0, 200.0);
    let mut t = Tester::mount(Constrain::loose(space).child(grid(1)));
    let size = t
        .frame()
        .only::<RenderGrid>()
        .expect("one grid")
        .size
        .expect("laid out");
    assert_eq!(size, Size::new(90.0, 30.0));
    assert_eq!(
        offsets(&mut t),
        [
            Offset::new(0.0, 0.0),
            Offset::new(70.0, 10.0),
            Offset::new(40.0, 20.0)
        ]
    );

    t.replace_root(Constrain::loose(space).child(grid(0)));
    assert_eq!(
        offsets(&mut t)[2],
        Offset::new(0.0, 20.0),
        "the changed cell relays the grid out"
    );
    t.finish();
}

#[test]
fn a_grid_puts_column_zero_at_the_start_edge_of_the_ambient_direction() {
    let mut t = Tester::mount(
        Constrain::loose(Size::new(200.0, 200.0))
            .child(Directionality::new(TextDirection::Rtl, grid(1))),
    );
    assert_eq!(
        offsets(&mut t),
        [
            Offset::new(80.0, 0.0),
            Offset::new(0.0, 10.0),
            Offset::new(40.0, 20.0)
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
