//! `Table` mounted in a window over `RenderTable`.

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::{RenderTable, TrackSize};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::ViewExt;
use flui_widgets::{SizedBox, Table, TableRow};

#[test]
pub(crate) fn table_mounts_render_table_and_lays_out_a_grid_row_major() {
    // Column 0 fixed at 30; column 1 (default Flex(1.0)) fills the 70px
    // remainder under the tight 100px width.
    let mut t = Tester::mount(
        Constrain::tight(Size::new(100.0, 200.0)).child(
            Table::new(vec![
                TableRow::new(vec![
                    SizedBox::new(1.0, 10.0).boxed(),
                    SizedBox::new(1.0, 20.0).boxed(),
                ]),
                TableRow::new(vec![
                    SizedBox::new(1.0, 5.0).boxed(),
                    SizedBox::new(1.0, 15.0).boxed(),
                ]),
            ])
            .column_widths([(0, TrackSize::Fixed(30.0))]),
        ),
    );

    t.frame()
        .only::<Mounted<RenderTable>>()
        .expect("a Table forms one RenderTable");
    let cells: Vec<(Option<Size>, Offset)> = boxes_under_fixture(&mut t)
        .into_iter()
        .map(|cell| (cell.size, cell.offset))
        .collect();
    assert_eq!(
        cells,
        [
            // Row 0 height = max(10, 20) = 20.
            (Some(Size::new(30.0, 10.0)), Offset::new(0.0, 0.0)),
            (Some(Size::new(70.0, 20.0)), Offset::new(30.0, 0.0)),
            // Row 1 (starts at y=20) height = max(5, 15) = 15.
            (Some(Size::new(30.0, 5.0)), Offset::new(0.0, 20.0)),
            (Some(Size::new(70.0, 15.0)), Offset::new(30.0, 20.0)),
        ],
        "cells row-major: row 0, column 0 first"
    );
    t.finish();
}

/// `Table`'s default column width and default vertical alignment reach the `RenderTable`,
/// and a `TableCell`'s own alignment overrides the default. One row of three cells 10,
/// 40 and 10 tall: every column is the default `Fixed(30)`, the row is 40 tall, the first
/// cell takes the default `Bottom` (40 − 10) and the third its own `Middle`
/// ((40 − 10)/2).
#[test]
pub(crate) fn table_defaults_reach_the_render_table() {
    use flui_rendering::parent_data::TableCellVerticalAlignment;
    use flui_widgets::TableCell;

    let mut t = Tester::mount(
        Constrain::loose(Size::new(200.0, 200.0)).child(
            Table::new(vec![TableRow::new(vec![
                SizedBox::new(1.0, 10.0).boxed(),
                SizedBox::new(1.0, 40.0).boxed(),
                TableCell::new(TableCellVerticalAlignment::Middle, SizedBox::new(1.0, 10.0))
                    .boxed(),
            ])])
            .default_column_width(TrackSize::Fixed(30.0))
            .default_vertical_alignment(TableCellVerticalAlignment::Bottom),
        ),
    );
    let cells: Vec<(Option<Size>, Offset)> = boxes_under_fixture(&mut t)
        .into_iter()
        .map(|cell| (cell.size, cell.offset))
        .collect();
    assert_eq!(
        cells,
        [
            (Some(Size::new(30.0, 10.0)), Offset::new(0.0, 30.0)),
            (Some(Size::new(30.0, 40.0)), Offset::new(30.0, 0.0)),
            (Some(Size::new(30.0, 10.0)), Offset::new(60.0, 15.0)),
        ],
    );
    t.finish();
}
