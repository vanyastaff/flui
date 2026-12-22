//! The pages a scrolled frame is measured on: the `scroll_frame` bench times them, and the perf
//! suite holds how many semantics nodes a scrolled frame describes and delivers on each.

use flui_painting::styling::Color;
use flui_view::ViewExt;
use flui_widgets::prelude::*;
use flui_widgets::{ColoredBox, OverflowBox, Padding, ScrollController, SingleChildScrollView};

/// The pages' window.
pub(crate) const WIDTH: u32 = 800;
pub(crate) const HEIGHT: u32 = 900;

/// How far one frame of a fling moves a page: 1 500 px/s at 120 Hz.
pub(crate) const STEP: f64 = 12.0;

const EXTENT: f64 = 64.0;

/// A page and the controller that scrolls it.
pub(crate) type Build = fn(ScrollController) -> BoxedView;

pub(crate) const PAGES: [(&str, Build); 4] = [
    ("column of 200 rows", column),
    ("lazy list", list),
    ("lazy list beside 200 rows", list_beside_a_pane),
    ("feed of card rows", feed),
];

fn row(index: usize) -> BoxedView {
    Padding::all(8.0)
        .child(Row::new((
            ColoredBox::new(Color::rgb(40, 90, 200)).child(SizedBox::square(40.0)),
            SizedBox::new(12.0, 1.0),
            Expanded::new(Column::new((
                Text::new(format!("Conversation {index}")),
                Text::new(format!("The last message of conversation {index}")),
            ))),
            Text::new(format!("{}:{:02}", index % 24, index % 60)),
        )))
        .into_view()
        .boxed()
}

fn rows(count: usize) -> Column {
    Column::new((0..count).map(row).collect::<Vec<_>>())
}

fn column(controller: ScrollController) -> BoxedView {
    SingleChildScrollView::new()
        .controller(controller)
        .child(rows(200))
        .boxed()
}

fn list(controller: ScrollController) -> BoxedView {
    ListView::builder(10_000, EXTENT, |index| (index < 10_000).then(|| row(index)))
        .controller(controller)
        .boxed()
}

fn list_beside_a_pane(controller: ScrollController) -> BoxedView {
    let pane = OverflowBox::new().max_height(20_000.0).child(rows(200));
    Row::new((
        Expanded::new(ClipRect::new().child(pane)),
        Expanded::new(list(controller)),
    ))
    .boxed()
}

/// A lazy list whose every row scrolls on its own, wider than the window.
fn feed(controller: ScrollController) -> BoxedView {
    let cards = |shelf: usize| {
        let cards = (0..12)
            .map(|card| {
                SizedBox::new(160.0, 48.0)
                    .child(Text::new(format!("Card {card} of shelf {shelf}")))
                    .boxed()
            })
            .collect::<Vec<_>>();
        let shelf = SingleChildScrollView::new()
            .scroll_direction(Axis::Horizontal)
            .child(Row::new(cards));
        SizedBox::new(f64::from(WIDTH), EXTENT).child(shelf).boxed()
    };
    ListView::builder(10_000, EXTENT, move |index| {
        (index < 10_000).then(|| cards(index))
    })
    .controller(controller)
    .boxed()
}
