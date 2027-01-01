//! What the trees of a running app show of elements that another shape would spare.

use flui_driver::protocol::inspect::{InspectLevel, InspectParams};
use flui_driver::protocol::method::{InspectRenderTree, InspectWidgetTree};
use flui_driver::spare::{Spare, Spares};
use flui_driver::{Driver, Launch};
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
        let rows = (0..self.rows)
            .map(|_| SizedBox::height(4.0).child(Container::new().child((self.row)())));
        Column::new(rows.map(ViewExt::boxed).collect::<Vec<_>>())
    }
}

/// What a list of `rows` of `row` has to spare.
fn spares(row: BuildRow, rows: usize) -> Vec<Spare> {
    let launch = Launch::headless(move || Rows { row, rows }).name("rows");
    let mut driver = Driver::launch(launch).expect("the headless app starts");
    let window = driver.main_window().expect("a window").id();
    let renders = InspectParams::new(window);
    let mut widgets = renders.clone();
    widgets.level = InspectLevel::Debug;
    let widgets = (driver.call::<InspectWidgetTree>(widgets)).expect("the widget tree");
    let renders = (driver.call::<InspectRenderTree>(renders)).expect("the render tree");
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
        // The second chain begins at the wrapper that ends the first.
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
    let rows: [(&str, BuildRow); 6] = [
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

/// A row whose cells are wrapped for their widths is told with the wrappers that the columns of a grid
/// save. Not one that holds spacers, nor one of two cells.
#[test]
fn a_row_of_cells_wrapped_for_their_widths_is_told() {
    fn row(cells: Vec<BoxedView>) -> BoxedView {
        SizedBox::height(4.0).child(Row::new(cells)).boxed()
    }
    fn sized() -> BoxedView {
        SizedBox::width(20.0).child(Text::new("a")).boxed()
    }
    fn rest() -> BoxedView {
        Expanded::new(Text::new("a")).boxed()
    }
    let told = spares(
        || row(vec![rest(), sized(), sized(), Text::new("a").boxed()]),
        ROWS,
    );
    let [spare] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(spare.shape, "Row of 4 cells");
    assert_eq!((spare.times, spare.elements), (ROWS, ROWS * 3));

    let spaced = || row(vec![rest(), sized(), SizedBox::width(4.0).boxed(), sized()]);
    assert_eq!(spares(spaced, ROWS), [], "a spacer");
    assert_eq!(spares(|| row(vec![rest(), sized()]), ROWS), [], "two cells");
    let of_any_height = || {
        let cells = vec![rest(), sized(), sized()];
        Column::new(vec![Row::new(cells).boxed()]).boxed()
    };
    assert_eq!(spares(of_any_height, ROWS), [], "the height is the cells'");
}
