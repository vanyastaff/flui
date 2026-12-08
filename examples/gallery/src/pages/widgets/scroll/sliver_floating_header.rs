use flui::prelude::*;
use flui::widgets::{CustomScrollView, FloatingHeaderSnapMode, SliverToBoxAdapter};

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(SliverFloatingHeader);

/// A floating header over twenty rows in a scroll view 240 pixels tall, in `snap_mode`.
fn rows_under_header(snap_mode: FloatingHeaderSnapMode) -> BoxedView {
    let header = SliverFloatingHeader::new(
        ColoredBox::new(swatch::SUBJECT).child(
            Padding::symmetric(12.0, 12.0)
                .child(Text::new("Scroll back a little and this header returns")),
        ),
    )
    .snap_mode(snap_mode);
    let mut slivers = vec![header.boxed()];
    slivers.extend((1..=20).map(|row| {
        SliverToBoxAdapter::new()
            .child(Padding::symmetric(12.0, 10.0).child(Text::new(format!("Row {row}"))))
            .boxed()
    }));
    SizedBox::height(240.0)
        .child(ColoredBox::new(swatch::GROUND).child(CustomScrollView::new(slivers)))
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "sliver-floating-header",
    title: "SliverFloatingHeader",
    summary: "A header that scrolls away with the content and returns as soon as it scrolls back.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "snap_mode(Overlay): the header returns over the rows",
            build: || rows_under_header(FloatingHeaderSnapMode::Overlay),
        },
        Story {
            name: "snap_mode(Scroll): the header pushes the rows as it returns",
            build: || rows_under_header(FloatingHeaderSnapMode::Scroll),
        },
    ],
};
