use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Grid, GridCell);

/// A box of `color`, `width` by `height`, at its own size at the top left of its cell.
fn cell(color: Color, width: f64, height: f64) -> BoxedView {
    stage::tile(color, width, height).boxed()
}

/// `grid` in an area 280 wide.
fn in_area(grid: Grid) -> BoxedView {
    stage::left(SizedBox::width(280.0).child(ColoredBox::new(swatch::GROUND).child(grid)))
}

pub(super) const PAGE: Page = Page {
    slug: "grid",
    title: "Grid",
    summary: "Lays its children out on a grid of column and row tracks, a child spanning several where its cell says so.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A column of 60, then two sharing the rest one to two, 8 apart",
            build: || {
                in_area(
                    Grid::new(
                        [
                            swatch::SUBJECT,
                            swatch::OTHER,
                            swatch::SUBJECT,
                            swatch::OTHER,
                            swatch::SUBJECT,
                            swatch::OTHER,
                        ]
                        .into_iter()
                        .map(|color| cell(color, 40.0, 24.0))
                        .collect::<Vec<BoxedView>>(),
                    )
                    .columns(vec![
                        TrackSize::Fixed(60.0),
                        TrackSize::Flex(1.0),
                        TrackSize::Flex(2.0),
                    ])
                    .gap(8.0),
                )
            },
        },
        Story {
            name: "A content column as wide as its widest child, beside one that fills the rest",
            build: || {
                in_area(
                    Grid::new(vec![
                        cell(swatch::SUBJECT, 32.0, 24.0),
                        cell(swatch::OTHER, 120.0, 24.0),
                        cell(swatch::SUBJECT, 96.0, 24.0),
                        cell(swatch::OTHER, 40.0, 24.0),
                    ])
                    .columns(vec![
                        TrackSize::Intrinsic { flex: None },
                        TrackSize::Flex(1.0),
                    ])
                    .gap(8.0),
                )
            },
        },
        Story {
            name: "A cell spanning two columns, one spanning two rows, and the rest in row order",
            build: || {
                in_area(
                    Grid::new(vec![
                        GridCell::new(cell(swatch::SUBJECT, 120.0, 24.0))
                            .column_span(2)
                            .boxed(),
                        GridCell::new(cell(swatch::OTHER, 40.0, 56.0))
                            .column(2)
                            .row(0)
                            .row_span(2)
                            .boxed(),
                        cell(swatch::SUBJECT, 40.0, 24.0),
                        cell(swatch::OTHER, 40.0, 24.0),
                        GridCell::new(cell(swatch::SUBJECT, 24.0, 24.0))
                            .alignment(Alignment::CENTER)
                            .boxed(),
                    ])
                    .columns(vec![TrackSize::Flex(1.0); 3])
                    .gap(8.0),
                )
            },
        },
    ],
};
