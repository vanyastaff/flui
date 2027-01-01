//! What the trees of a running app show of elements that another shape would spare.

use flui_driver::protocol::inspect::{InspectLevel, InspectParams, InspectReading};
use flui_driver::protocol::method::{InspectRenderTree, InspectWidgetTree};
use flui_driver::protocol::tree::Place;
use flui_driver::spare::{Spare, Spares};
use flui_driver::{Driver, Launch};
use flui_painting::AlignmentDirectional;
use flui_painting::typography::TextAlign;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::prelude::*;

/// Builds the content of one row.
type BuildRow = fn() -> BoxedView;

/// The rows of a list: as many as make a place of one spare element worth telling.
const ROWS: usize = 50;

#[derive(Clone, StatelessView)]
struct Rows {
    row: BuildRow,
    rows: usize,
}

impl StatelessView for Rows {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        // The height of a row is not what it is under: a `Container` that states nothing holds it.
        let height = 240.0 / self.rows as f64;
        let held = |row: BoxedView| SizedBox::height(height).child(Container::new().child(row));
        let rows = (0..self.rows).map(|_| held((self.row)()));
        Column::new(rows.map(ViewExt::boxed).collect::<Vec<_>>())
    }
}

/// The widget tree and the render tree of a list of `rows` of `row`.
fn trees(row: BuildRow, rows: usize) -> [InspectReading; 2] {
    let launch = Launch::headless(move || Rows { row, rows }).name("rows");
    let mut driver = Driver::launch(launch).expect("the headless app starts");
    let window = driver.main_window().expect("a window").id();
    let renders = InspectParams::new(window);
    let mut widgets = renders.clone();
    widgets.level = InspectLevel::Debug;
    [
        (driver.call::<InspectWidgetTree>(widgets)).expect("the widget tree"),
        (driver.call::<InspectRenderTree>(renders)).expect("the render tree"),
    ]
}

/// What a list of `rows` of `row` has to spare.
fn spares(row: BuildRow, rows: usize) -> Vec<Spare> {
    let [widgets, renders] = trees(row, rows);
    let mut spares = Spares::default();
    spares.take(&widgets, &renders);
    spares.told()
}

/// A chain of wrappers in the order a `Container` holds its layers in is told once, with the place its
/// outermost is created at and the elements that one `Container` saves.
#[test]
fn a_chain_of_wrappers_in_the_order_of_a_container_is_told() {
    let rows: [(&str, usize, BuildRow); 5] = [
        ("SizedBox > Align", 1, || {
            SizedBox::width(20.0)
                .child(Align::new(Alignment::CENTER_LEFT).child(Text::new("a")))
                .boxed()
        }),
        ("Container > Center", 1, || {
            Container::new()
                .width(20.0)
                .color(Color::WHITE)
                .child(Center::new().child(Text::new("a")))
                .boxed()
        }),
        (
            "Padding > SizedBox > ColoredBox > Padding > Center",
            4,
            || {
                let inner = Padding::all(1.0).child(Center::new().child(Text::new("a")));
                let sized = SizedBox::width(20.0).child(ColoredBox::new(Color::WHITE).child(inner));
                Padding::all(1.0).child(sized).boxed()
            },
        ),
        // The padding and the colour of a `Container` stand inside an alignment: it ends the chain.
        ("SizedBox > Center", 1, || {
            let pill = Container::new()
                .padding(EdgeInsets::all(1.0))
                .color(Color::WHITE)
                .child(Text::new("a"));
            SizedBox::width(20.0)
                .child(Center::new().child(pill))
                .boxed()
        }),
        ("ColoredBox > Padding", 1, || {
            ColoredBox::new(Color::WHITE)
                .child(Padding::all(1.0).child(Text::new("a")))
                .boxed()
        }),
    ];
    for (shape, each, row) in rows {
        let told = spares(row, ROWS);
        let [spare] = told.as_slice() else {
            panic!("{shape}: {told:?}");
        };
        assert_eq!(spare.shape, shape);
        assert_eq!(
            (spare.times, spare.elements),
            (ROWS, ROWS * each),
            "{shape}"
        );
        assert!(
            spare.created_at.contains("tests/spare.rs:"),
            "{shape}: {}",
            spare.created_at
        );
    }
}

/// Wrappers that one `Container` lays out otherwise are left alone, and so is a place with little to spare.
#[test]
fn wrappers_that_one_container_does_not_stand_for_are_not_told() {
    let rows: [(&str, BuildRow); 7] = [
        ("a ground with hard edges", || {
            let ground = ColoredBox::new(Color::WHITE).anti_alias(false);
            SizedBox::width(20.0)
                .child(ground.child(Text::new("a")))
                .boxed()
        }),
        ("limits inside an alignment", || {
            Center::new()
                .child(SizedBox::width(20.0).child(Text::new("a")))
                .boxed()
        }),
        ("an alignment sized by its child", || {
            let ground = ColoredBox::new(Color::WHITE).child(Text::new("a"));
            SizedBox::width(20.0)
                .child(
                    Align::new(Alignment::CENTER)
                        .width_factor(1.0)
                        .child(ground),
                )
                .boxed()
        }),
        ("two limits", || {
            SizedBox::width(20.0)
                .child(Container::new().width(10.0).child(Text::new("a")))
                .boxed()
        }),
        ("a margin inside limits", || {
            SizedBox::width(20.0)
                .child(
                    Container::new()
                        .margin(EdgeInsets::all(1.0))
                        .child(Text::new("a")),
                )
                .boxed()
        }),
        ("a transform", || {
            Container::new()
                .width(20.0)
                .transform(Matrix4::translation(1.0, 0.0, 0.0))
                .child(Center::new().child(Text::new("a")))
                .boxed()
        }),
        ("one wrapper", || {
            Padding::all(1.0).child(Text::new("a")).boxed()
        }),
    ];
    for (why, row) in rows {
        assert_eq!(spares(row, ROWS), [], "{why}");
    }
    let chain = || {
        SizedBox::width(20.0)
            .child(Center::new().child(Text::new("a")))
            .boxed()
    };
    assert_eq!(spares(chain, ROWS - 1), [], "too few");
}

/// A wrapper that a widget of the framework puts around the application's ends no chain of the
/// application's and is in none.
#[test]
fn a_wrapper_of_the_framework_is_in_no_chain() {
    let safe = || {
        let sized = SizedBox::width(20.0).child(Center::new().child(Text::new("a")));
        SafeArea::new(sized).minimum(EdgeInsets::all(1.0)).boxed()
    };
    let told = spares(safe, ROWS);
    let [spare] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(spare.shape, "SizedBox > Center");
    assert_eq!(spare.elements, ROWS);
}

/// Of several screens, the one with the most at a place is told.
#[test]
fn a_place_is_told_by_the_screen_with_the_most() {
    let chain: BuildRow = || {
        SizedBox::width(20.0)
            .child(Center::new().child(Text::new("a")))
            .boxed()
    };
    let mut spares = Spares::default();
    for rows in [ROWS, ROWS + 7, ROWS + 1] {
        let [widgets, renders] = trees(chain, rows);
        spares.take(&widgets, &renders);
    }
    let told = spares.told();
    let counts: Vec<_> = (told.iter())
        .map(|spare| (spare.times, spare.elements))
        .collect();
    assert_eq!(counts, [(ROWS + 7, ROWS + 7)], "{told:?}");
}

fn sized() -> BoxedView {
    SizedBox::width(20.0).child(Text::new("a")).boxed()
}

fn rest() -> BoxedView {
    Expanded::new(Text::new("a")).boxed()
}

/// A row whose cells are wrapped for their widths is told with the wrappers that the columns of a grid
/// save, under a parent of either kind that fixes its height.
#[test]
fn a_row_of_cells_wrapped_for_their_widths_is_told() {
    let rows: [(&str, usize, BuildRow); 4] = [
        ("under a `SizedBox`", 3, || {
            SizedBox::height(4.0)
                .child(Row::new(vec![rest(), sized(), sized()]).spacing(2.0))
                .boxed()
        }),
        ("under a `Container`", 3, || {
            Container::new()
                .height(4.0)
                .child(Row::new(vec![rest(), sized(), sized()]))
                .boxed()
        }),
        ("under a chain", 3, || {
            Padding::all(1.0)
                .child(SizedBox::height(4.0).child(Row::new(vec![rest(), sized(), sized()])))
                .boxed()
        }),
        ("with a cell that fills its column", 2, || {
            let filled = ColoredBox::new(Color::WHITE).child(Text::new("a"));
            let cells = vec![rest(), sized(), SizedBox::width(20.0).child(filled).boxed()];
            SizedBox::height(4.0).child(Row::new(cells)).boxed()
        }),
    ];
    for (why, each, row) in rows {
        let told = spares(row, ROWS);
        let Some(spare) = told
            .iter()
            .find(|spare| spare.shape == "Row of 3 sized cells")
        else {
            panic!("{why}: {told:?}");
        };
        assert_eq!((spare.times, spare.elements), (ROWS, ROWS * each), "{why}");
    }
}

/// A row that a grid would place otherwise, or would have to measure, is left alone.
#[test]
fn a_row_that_a_grid_places_otherwise_is_not_told() {
    fn row(cells: Vec<BoxedView>) -> BoxedView {
        SizedBox::height(4.0).child(Row::new(cells)).boxed()
    }
    let rows: [(&str, BuildRow); 13] = [
        ("a spacer", || {
            row(vec![rest(), sized(), SizedBox::width(4.0).boxed(), sized()])
        }),
        ("two cells", || row(vec![rest(), sized()])),
        ("a cell of its own width", || {
            row(vec![rest(), sized(), sized(), Text::new("a").boxed()])
        }),
        ("a cell with a height", || {
            let tall = SizedBox::new(20.0, 2.0).child(Text::new("a"));
            row(vec![rest(), sized(), sized(), tall.boxed()])
        }),
        ("an expanded ground", || {
            let ground = ColoredBox::new(Color::WHITE).child(Text::new("a"));
            row(vec![Expanded::new(ground).boxed(), sized(), sized()])
        }),
        ("texts at the end edge", || {
            let end = || {
                let text = Text::new("a").align(TextAlign::End);
                SizedBox::width(20.0).child(text).boxed()
            };
            row(vec![
                rest(),
                sized(),
                end(),
                Expanded::new(Text::new("a").align(TextAlign::End)).boxed(),
            ])
        }),
        ("stretched cells", || {
            let cells = Row::new(vec![rest(), sized(), sized()]);
            let stretched = cells.cross_axis_alignment(CrossAxisAlignment::Stretch);
            SizedBox::height(4.0).child(stretched).boxed()
        }),
        ("cells that overlap", || {
            let cells = Row::new(vec![rest(), sized(), sized()]).spacing(-2.0);
            SizedBox::height(4.0).child(cells).boxed()
        }),
        ("an expanded row no wider than its cells", || {
            let short = Row::new(vec![Text::new("a").boxed()]).main_axis_size(MainAxisSize::Min);
            row(vec![Expanded::new(short).boxed(), sized(), sized()])
        }),
        ("a left text read from the right", || {
            let left = Text::new("a")
                .align(TextAlign::Left)
                .direction(flui_foundation::TextDirection::Rtl);
            row(vec![Expanded::new(left).boxed(), sized(), sized()])
        }),
        ("no cell that takes the rest", || {
            row(vec![sized(), sized(), sized()])
        }),
        ("a parent with a width alone", || {
            Container::new()
                .width(200.0)
                .child(Row::new(vec![rest(), sized(), sized()]))
                .boxed()
        }),
        ("a parent that aligns it", || {
            Container::new()
                .height(4.0)
                .alignment(Alignment::CENTER)
                .child(Row::new(vec![rest(), sized(), sized()]))
                .boxed()
        }),
    ];
    for (why, row) in rows {
        assert_eq!(spares(row, ROWS), [], "{why}");
    }
}

/// Where each text and each ground of `row` is shown, the grounds with their sizes.
fn shown(row: BuildRow) -> Vec<String> {
    let [_, renders] = trees(row, 3);
    let nodes = renders.nodes.iter().map(Place::node);
    nodes
        .filter_map(|node| {
            let at = node.shown.as_ref()?.rect;
            match node.kind.as_str() {
                // Its box is as wide as its room, and its words begin at the same place.
                "RenderParagraph" => Some(format!("text at {} {} of {}", at.x, at.y, at.height)),
                "RenderDecoratedBox" => Some(format!("ground {at:?}")),
                _ => None,
            }
        })
        .collect()
}

/// What is told to take the place of a shape shows the same.
#[test]
fn the_shape_told_shows_what_the_spare_one_does() {
    fn ground(width: f64) -> BoxedView {
        let sized = SizedBox::new(width, 2.0);
        ColoredBox::new(Color::WHITE).child(sized).boxed()
    }
    let pairs: [(&str, BuildRow, BuildRow); 2] = [
        (
            "a chain",
            || {
                let inner = Padding::all(1.0).child(Center::new().child(ground(3.0)));
                let sized = SizedBox::new(40.0, 20.0).child(inner);
                Padding::all(2.0).child(sized).boxed()
            },
            || {
                Container::new()
                    .margin(EdgeInsets::all(2.0))
                    .width(40.0)
                    .height(20.0)
                    .padding(EdgeInsets::all(1.0))
                    .alignment(Alignment::CENTER)
                    .child(ground(3.0))
                    .boxed()
            },
        ),
        (
            "a row with a cell that takes the rest",
            || {
                let aligned = Align::new(Alignment::CENTER_RIGHT).child(ground(3.0));
                let cells = vec![
                    sized(),
                    rest(),
                    SizedBox::width(30.0).child(aligned).boxed(),
                    SizedBox::width(20.0).child(ground(20.0)).boxed(),
                ];
                SizedBox::height(30.0)
                    .child(Row::new(cells).spacing(4.0))
                    .boxed()
            },
            || {
                let aligned = Align::new(Alignment::CENTER_RIGHT).child(ground(3.0));
                let cells = vec![
                    Text::new("a").boxed(),
                    Text::new("a").boxed(),
                    aligned.boxed(),
                    SizedBox::width(20.0).child(ground(20.0)).boxed(),
                ];
                let grid = Grid::new(cells)
                    .columns(vec![
                        TrackSize::Fixed(20.0),
                        TrackSize::Flex(1.0),
                        TrackSize::Fixed(30.0),
                        TrackSize::Fixed(20.0),
                    ])
                    .rows(vec![TrackSize::Flex(1.0)])
                    .alignment(AlignmentDirectional::CENTER_START)
                    .column_gap(4.0);
                SizedBox::height(30.0).child(grid).boxed()
            },
        ),
    ];
    for (why, spare, told) in pairs {
        assert!(!spares(spare, ROWS).is_empty(), "{why} is told");
        let before = shown(spare);
        assert!(before.len() >= 3, "{why}: {before:?}");
        assert_eq!(before, shown(told), "{why}");
    }
}
