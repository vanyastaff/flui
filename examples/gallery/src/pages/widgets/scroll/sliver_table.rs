use flui::painting::styling::{BorderSide, BorderStyle, BoxDecoration};
use flui::prelude::*;
use flui::widgets::{RowExtent, SliverTable};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SliverTable);

const CONTENT: TrackSize = TrackSize::Intrinsic { flex: None };

/// A row of three texts with room around each.
fn row(cells: [String; 3]) -> TableRow {
    TableRow::new(
        cells
            .into_iter()
            .map(|text| Padding::symmetric(12.0, 8.0).child(Text::new(text)).boxed())
            .collect::<Vec<BoxedView>>(),
    )
}

/// `rows` orders under a header, each row `extent` tall, in a scroll view 240 tall.
fn orders(rows: usize, extent: RowExtent, note: fn(usize) -> String) -> SliverTable {
    let header = ["Order", "State", "Note"].map(str::to_owned);
    SliverTable::new(
        [CONTENT, CONTENT, TrackSize::Flex(1.0)],
        extent,
        rows,
        move |index| {
            let state = if index.is_multiple_of(3) {
                "Paid"
            } else {
                "Sent"
            };
            row([
                format!("No. {}", 1_000 + index),
                state.to_owned(),
                note(index),
            ])
        },
    )
    .header(row(header).decoration(BoxDecoration::with_color(swatch::OTHER)))
}

fn shown(table: SliverTable) -> BoxedView {
    stage::ground(240.0, CustomScrollView::new((table,)))
}

pub(super) const PAGE: Page = Page {
    slug: "sliver-table",
    title: "SliverTable",
    summary: "A long table in a page: rows are built as they scroll in, and columns keep the \
              widths the first window of rows measured.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "10 000 rows of 40, two columns as wide as their content, the header stays",
            build: || {
                shown(orders(10_000, RowExtent::fixed(40.0), |index| {
                    format!("Row {index}")
                }))
            },
        },
        Story {
            name: "RowExtent::content: each row as tall as its text",
            build: || {
                shown(orders(500, RowExtent::content(40.0), |index| {
                    "A note that wraps. ".repeat(1 + index % 4)
                }))
            },
        },
        Story {
            name: "A border is the whole table's",
            build: || {
                let line = BorderSide::new(swatch::LINE, 1.0, BorderStyle::Solid);
                shown(
                    orders(30, RowExtent::fixed(40.0), |index| format!("Row {index}"))
                        .border(TableBorder::all(line)),
                )
            },
        },
    ],
};
