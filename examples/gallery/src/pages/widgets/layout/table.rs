use flui::painting::styling::{
    BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration,
};
use flui::painting::typography::TextStyle;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Table, TableCell);

/// A cell `width` by `height` of `color`, at its own size inside the table's cell.
fn cell(color: Color, width: f64, height: f64) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(stage::tile(color, width, height))
        .boxed()
}

/// Two rows of three cells of different sizes.
fn rows() -> Vec<TableRow> {
    vec![
        TableRow::new(vec![
            cell(swatch::SUBJECT, 24.0, 24.0),
            cell(swatch::OTHER, 64.0, 16.0),
            cell(swatch::SUBJECT, 40.0, 32.0),
        ]),
        TableRow::new(vec![
            cell(swatch::OTHER, 48.0, 16.0),
            cell(swatch::SUBJECT, 32.0, 24.0),
            cell(swatch::OTHER, 24.0, 16.0),
        ]),
    ]
}

/// `table` in an area 280 wide.
fn in_area(table: Table) -> BoxedView {
    stage::left(SizedBox::width(280.0).child(ColoredBox::new(swatch::GROUND).child(table)))
}

/// A hairline that shows where the columns and rows are.
fn grid() -> TableBorder {
    TableBorder::all(line(1.0))
}

fn line(width: f64) -> BorderSide {
    BorderSide::new(Color::rgb(60, 64, 72), width, BorderStyle::Solid)
}

/// A row 48 tall whose second cell holds `second`.
fn row_of(second: BoxedView) -> Vec<TableRow> {
    vec![TableRow::new(vec![
        cell(swatch::OTHER, 32.0, 48.0),
        second,
        Text::new("Large")
            .style(TextStyle::new().with_font_size(32.0))
            .boxed(),
    ])]
}

/// Every place a cell takes in a row taller than itself.
const VERTICAL_ALIGNMENTS: [(&str, TableCellVerticalAlignment); 5] = [
    (
        "TableCellVerticalAlignment::Top",
        TableCellVerticalAlignment::Top,
    ),
    (
        "TableCellVerticalAlignment::Middle",
        TableCellVerticalAlignment::Middle,
    ),
    (
        "TableCellVerticalAlignment::Bottom",
        TableCellVerticalAlignment::Bottom,
    ),
    (
        "TableCellVerticalAlignment::Fill",
        TableCellVerticalAlignment::Fill,
    ),
    (
        "TableCellVerticalAlignment::Baseline",
        TableCellVerticalAlignment::Baseline,
    ),
];

/// A column width as code writes it, built when its case is.
type Width = fn() -> TableColumnWidth;

/// Each kind of column width, alone.
const WIDTHS: [(&str, Width); 4] = [
    ("TableColumnWidth::Flex(1.0)", || {
        TableColumnWidth::Flex(1.0)
    }),
    ("TableColumnWidth::Fixed(72.0)", || {
        TableColumnWidth::Fixed(72.0)
    }),
    ("TableColumnWidth::Fraction(0.25)", || {
        TableColumnWidth::Fraction(0.25)
    }),
    ("TableColumnWidth::Intrinsic { flex: None }", || {
        TableColumnWidth::Intrinsic { flex: None }
    }),
];

/// The widths that combine two others, and an intrinsic width that also shares what is left.
const COMBINED_WIDTHS: [(&str, Width); 3] = [
    ("Max(Fixed(72.0), Intrinsic { flex: None })", || {
        TableColumnWidth::Max(
            Box::new(TableColumnWidth::Fixed(72.0)),
            Box::new(TableColumnWidth::Intrinsic { flex: None }),
        )
    }),
    ("Min(Fixed(40.0), Intrinsic { flex: None })", || {
        TableColumnWidth::Min(
            Box::new(TableColumnWidth::Fixed(40.0)),
            Box::new(TableColumnWidth::Intrinsic { flex: None }),
        )
    }),
    ("Intrinsic { flex: Some(1.0) }", || {
        TableColumnWidth::Intrinsic { flex: Some(1.0) }
    }),
];

/// A border as code writes it, or none.
type Border = fn() -> Option<TableBorder>;

/// A table with no border, and each way one is made.
const BORDERS: [(&str, Border); 4] = [
    ("no border", || None),
    ("TableBorder::all(..)", || Some(TableBorder::all(line(2.0)))),
    ("TableBorder::symmetric(inside, outside)", || {
        Some(TableBorder::symmetric(line(1.0), line(4.0)))
    }),
    ("TableBorder::all(..).with_border_radius(..)", || {
        Some(TableBorder::all(line(2.0)).with_border_radius(BorderRadius::circular(12.0)))
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "table",
    title: "Table",
    summary: "Lays its children out in rows and columns, each column at one width and each row at one height.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Two rows of three cells, the columns sharing the width",
            build: || in_area(Table::new(rows()).border(grid())),
        },
        Story {
            name: "Each kind of width as the default of every column",
            build: || {
                stage::cases(296.0, &WIDTHS, |width| {
                    in_area(
                        Table::new(rows())
                            .default_column_width(width())
                            .border(grid()),
                    )
                })
            },
        },
        Story {
            name: "A width that combines two, and an intrinsic one that flexes, for every column",
            build: || {
                stage::cases(296.0, &COMBINED_WIDTHS, |width| {
                    in_area(
                        Table::new(rows())
                            .default_column_width(width())
                            .border(grid()),
                    )
                })
            },
        },
        Story {
            name: "Widths by column: the first fixed at 40, the last a quarter, the middle the rest",
            build: || {
                in_area(
                    Table::new(rows())
                        .column_widths([
                            (0, TableColumnWidth::Fixed(40.0)),
                            (2, TableColumnWidth::Fraction(0.25)),
                        ])
                        .border(grid()),
                )
            },
        },
        Story {
            name: "Every default vertical alignment of a cell 24 tall in a row 48 tall",
            build: || {
                stage::cases(296.0, &VERTICAL_ALIGNMENTS, |alignment| {
                    in_area(
                        Table::new(row_of(
                            ColoredBox::new(swatch::SUBJECT)
                                .child(Text::new("Cell"))
                                .boxed(),
                        ))
                        .default_vertical_alignment(alignment)
                        .border(grid()),
                    )
                })
            },
        },
        Story {
            name: "Every vertical alignment a TableCell gives its own cell",
            build: || {
                stage::cases(296.0, &VERTICAL_ALIGNMENTS, |alignment| {
                    in_area(
                        Table::new(row_of(
                            TableCell::new(
                                alignment,
                                ColoredBox::new(swatch::SUBJECT).child(Text::new("Cell")),
                            )
                            .boxed(),
                        ))
                        .border(grid()),
                    )
                })
            },
        },
        Story {
            name: "Each TextBaseline of cells on their baselines",
            build: || {
                stage::cases(
                    296.0,
                    &[
                        ("TextBaseline::Alphabetic", TextBaseline::Alphabetic),
                        ("TextBaseline::Ideographic", TextBaseline::Ideographic),
                    ],
                    |baseline| {
                        in_area(
                            Table::new(row_of(Text::new("Cell").boxed()))
                                .default_vertical_alignment(TableCellVerticalAlignment::Baseline)
                                .text_baseline(baseline)
                                .border(grid()),
                        )
                    },
                )
            },
        },
        Story {
            name: "Borders: none, every line, the inside and the outside apart, rounded corners",
            build: || {
                stage::cases(296.0, &BORDERS, |border| {
                    let table = Table::new(rows());
                    in_area(match border() {
                        Some(border) => table.border(border),
                        None => table,
                    })
                })
            },
        },
        Story {
            name: "A row with a decoration behind its cells",
            build: || {
                let mut rows = rows();
                let last = rows.pop().expect("BUG: the rows of this page are two");
                rows.push(last.decoration(BoxDecoration::with_color(Color::rgb(255, 236, 179))));
                in_area(Table::new(rows).border(grid()))
            },
        },
    ],
};
