use flui::geometry::Offset;
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
};
use flui::prelude::*;
use flui::widgets::{CustomScrollView, PinnedHeaderSliver, SliverToBoxAdapter};

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(DecoratedSliver);

/// The height of each of the decorated sliver's twelve rows.
const ROW: f64 = 30.0;

/// The room above and below the decorated sliver, so a shadow has somewhere to show.
const MARGIN: f64 = 24.0;

/// Where the rounded stories open: the decorated sliver's first rows are scrolled off, so a
/// corner drawn at the visible edge would show there, and its own corners show only at its end.
const PAST_THE_START: f64 = MARGIN + 6.0 * ROW;

/// The corner radius of the rounded decorations.
const RADIUS: f64 = 16.0;

/// A rounded decoration with a border, on the subject's colour.
fn rounded() -> BoxDecoration {
    BoxDecoration::with_color(swatch::SUBJECT.with_alpha(64))
        .set_border(Some(Border::all(BorderSide::new(
            swatch::LINE,
            2.0,
            BorderStyle::Solid,
        ))))
        .set_border_radius(Some(BorderRadius::circular(RADIUS)))
}

/// A sliver of twelve labelled rows, the content a decoration covers.
fn rows() -> SliverToBoxAdapter {
    SliverToBoxAdapter::new().child(Column::new(
        (1..=12)
            .map(|row| {
                SizedBox::height(ROW)
                    .child(Padding::symmetric(16.0, 6.0).child(Text::new(format!("Row {row}"))))
                    .boxed()
            })
            .collect::<Vec<BoxedView>>(),
    ))
}

/// Room before or after the decorated sliver.
fn room(height: f64) -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::height(height))
        .into_view()
        .boxed()
}

/// A scroll view 200 high of `decorated` between two margins, opened at `offset`, clipped at
/// `clip`.
fn scroll_view(decorated: BoxedView, offset: f64, clip: Clip) -> BoxedView {
    SizedBox::height(200.0)
        .child(
            ColoredBox::new(swatch::GROUND).child(
                CustomScrollView::new(vec![room(MARGIN), decorated, room(400.0)])
                    .controller(ScrollController::with_initial_scroll_offset(offset))
                    .clip_behavior(clip),
            ),
        )
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "decorated-sliver",
    title: "DecoratedSliver",
    summary: "Paint a decoration behind or in front of a sliver, over everything it can paint.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Scrolled past its start, the rounded corners stay at the rows' real ends",
            build: || {
                scroll_view(
                    DecoratedSliver::new(rounded(), rows()).into_view().boxed(),
                    PAST_THE_START,
                    Clip::HardEdge,
                )
            },
        },
        Story {
            name: "foreground(): the decoration paints over the rows",
            build: || {
                scroll_view(
                    DecoratedSliver::new(
                        BoxDecoration::with_color(swatch::OTHER.with_alpha(96)),
                        rows(),
                    )
                    .foreground()
                    .into_view()
                    .boxed(),
                    0.0,
                    Clip::HardEdge,
                )
            },
        },
        Story {
            name: "Around a pinned header, the decoration follows the header",
            build: || {
                let header = PinnedHeaderSliver::new(
                    SizedBox::height(40.0).child(Center::new().child(Text::new("Pinned header"))),
                );
                scroll_view(
                    DecoratedSliver::new(
                        BoxDecoration::with_color(swatch::OTHER)
                            .set_border_radius(Some(BorderRadius::circular(8.0))),
                        header,
                    )
                    .into_view()
                    .boxed(),
                    120.0,
                    Clip::HardEdge,
                )
            },
        },
        Story {
            name: "A shadow past the scroll view shows only at clip_behavior(Clip::None)",
            build: || {
                let shadowed = || {
                    DecoratedSliver::new(
                        rounded().set_box_shadow(Some(vec![BoxShadow::new(
                            Color::rgba(0, 0, 0, 128),
                            Offset::new(0.0, 4.0),
                            12.0,
                            4.0,
                        )])),
                        rows(),
                    )
                    .into_view()
                    .boxed()
                };
                Column::new(vec![
                    scroll_view(shadowed(), PAST_THE_START, Clip::HardEdge),
                    SizedBox::height(MARGIN).boxed(),
                    scroll_view(shadowed(), PAST_THE_START, Clip::None),
                ])
                .boxed()
            },
        },
    ],
};
