use flui::prelude::*;
use flui::widgets::{ItemExtentDelegate, ItemExtentDimensions};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SliverVariedExtentList);

/// Rows 32 and 56 px high in turn, whatever the window.
#[derive(Debug)]
struct Alternating;

impl ItemExtentDelegate for Alternating {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        if index.is_multiple_of(2) { 32.0 } else { 56.0 }
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// Rows a tenth as tall as the list is wide, so a wider window gives taller rows.
#[derive(Debug)]
struct TenthOfTheWidth;

impl ItemExtentDelegate for TenthOfTheWidth {
    fn extent(&self, _index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        dimensions.cross_axis_extent / 10.0
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// Row `index`: a band of the subject's or the other color, labelled with its number.
fn row(index: usize) -> BoxedView {
    let color = if index.is_multiple_of(2) {
        swatch::SUBJECT
    } else {
        swatch::OTHER
    };
    ColoredBox::new(color)
        .child(Padding::symmetric(12.0, 4.0).child(Text::new(format!("Row {index}"))))
        .boxed()
}

/// `count` rows whose extents `delegate` gives, in a scroll view 240 tall.
fn rows(count: usize, delegate: impl ItemExtentDelegate) -> BoxedView {
    stage::ground(
        240.0,
        CustomScrollView::new((SliverVariedExtentList::builder(count, delegate, |index| {
            Some(row(index))
        }),)),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "sliver-varied-extent-list",
    title: "SliverVariedExtentList",
    summary: "Lays each row out at the extent a delegate gives its index, without building it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "200 rows of 32 and 56 in turn: the scroll extent is exact from the first frame",
            build: || rows(200, Alternating),
        },
        Story {
            name: "Rows a tenth as tall as the list is wide",
            build: || rows(50, TenthOfTheWidth),
        },
    ],
};
