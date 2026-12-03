use flui::painting::styling::{BorderRadius, BorderRadiusExt};
use flui::prelude::*;
use flui::widgets::{CustomScrollView, PinnedHeaderSliver, SliverToBoxAdapter};

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(SliverClipRect, SliverClipRRect);

/// The height of the pinned header above the clipped sliver.
const HEADER: f64 = 40.0;

/// The height of each of the clipped sliver's twelve rows.
const ROW: f64 = 30.0;

/// Where the rectangle's stories open: the clipped sliver's rows 3 and 4 lie under the header.
const UNDER_THE_HEADER: f64 = HEADER + 2.0 * ROW;

/// Where the rounded clip's stories open: the clipped sliver's last two rows are left, the first
/// of them under the header, so a clip that follows the header's edge draws its corners there
/// and one that keeps its shape slides them under the header.
const AT_THE_END: f64 = HEADER + 10.0 * ROW;

/// The corner radius of the rounded clip.
const RADIUS: f64 = 16.0;

/// A pinned header, half see-through so that what scrolls under it shows unless a clip cuts it.
fn header() -> BoxedView {
    PinnedHeaderSliver::new(
        SizedBox::height(HEADER).child(
            ColoredBox::new(swatch::OTHER.with_alpha(128))
                .child(Center::new().child(Text::new("Pinned header"))),
        ),
    )
    .into_view()
    .boxed()
}

/// A sliver of twelve rows on the subject's colour, the content a clip cuts.
fn rows() -> SliverToBoxAdapter {
    SliverToBoxAdapter::new().child(
        ColoredBox::new(swatch::SUBJECT).child(Column::new(
            (1..=12)
                .map(|row| {
                    SizedBox::height(ROW)
                        .child(
                            Padding::symmetric(12.0, 6.0)
                                .child(Text::new(format!("Clipped row {row}"))),
                        )
                        .boxed()
                })
                .collect::<Vec<BoxedView>>(),
        )),
    )
}

/// A scroll view of a pinned header, `clipped` and room to scroll past both, opened at
/// `offset`.
fn scroll_view(clipped: BoxedView, offset: f64) -> BoxedView {
    let room = SliverToBoxAdapter::new()
        .child(SizedBox::height(400.0))
        .into_view()
        .boxed();
    SizedBox::height(200.0)
        .child(
            ColoredBox::new(swatch::GROUND).child(
                CustomScrollView::new(vec![header(), clipped, room])
                    .controller(ScrollController::with_initial_scroll_offset(offset)),
            ),
        )
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "sliver-clip",
    title: "SliverClipRect, SliverClipRRect",
    summary: "Clip a sliver to a rectangle or a rounded rectangle, kept clear of a pinned header.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "SliverClipRect: scrolled under the header, the rows are cut at its edge",
            build: || {
                scroll_view(
                    SliverClipRect::new(rows()).into_view().boxed(),
                    UNDER_THE_HEADER,
                )
            },
        },
        Story {
            name: "overlap_behavior(None): the rows show through the header",
            build: || {
                scroll_view(
                    SliverClipRect::new(rows())
                        .overlap_behavior(ClipOverlapBehavior::None)
                        .into_view()
                        .boxed(),
                    UNDER_THE_HEADER,
                )
            },
        },
        Story {
            name: "SliverClipRRect: the rounded corners follow the header's edge",
            build: || {
                scroll_view(
                    SliverClipRRect::new(BorderRadius::circular(RADIUS), rows())
                        .into_view()
                        .boxed(),
                    AT_THE_END,
                )
            },
        },
        Story {
            name: "overlap_behavior(PreserveShape): the corners slide under the header whole",
            build: || {
                scroll_view(
                    SliverClipRRect::new(BorderRadius::circular(RADIUS), rows())
                        .overlap_behavior(ClipOverlapBehavior::PreserveShape)
                        .into_view()
                        .boxed(),
                    AT_THE_END,
                )
            },
        },
    ],
};
