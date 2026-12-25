use flui::geometry::Point;
use flui::painting::Alignment;
use flui::painting::paint::{ColorMatrix, FilterLength, ImageFilter, TileMode};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(ImageFiltered);

const TWO: FilterLength = FilterLength::new(2.0);

const FOUR: FilterLength = FilterLength::new(4.0);

/// A filter as code writes it.
type Filter = fn() -> ImageFilter;

/// A box of each swatch color with a word between them.
fn picture() -> BoxedView {
    Row::new((
        stage::tile(swatch::SUBJECT, 32.0, 32.0).boxed(),
        Text::new("Spoiler").boxed(),
        stage::tile(swatch::OTHER, 32.0, 32.0).boxed(),
    ))
    .main_axis_size(MainAxisSize::Min)
    .spacing(8.0)
    .boxed()
}

/// `filtered` over the picture with 16 around it for what the filter spills, inside a clip.
fn on_ground(filtered: ImageFiltered) -> BoxedView {
    stage::left(ClipRect::new().child(Padding::all(16.0).child(filtered.child(picture()))))
}

const FILTERS: [(&str, Filter); 6] = [
    ("ImageFilter::blur(TWO)", || ImageFilter::blur(TWO)),
    ("ImageFilter::blur_directional(FOUR, ZERO)", || {
        ImageFilter::blur_directional(FOUR, FilterLength::ZERO)
    }),
    ("ImageFilter::dilate(TWO)", || ImageFilter::dilate(TWO)),
    ("ImageFilter::erode(TWO)", || ImageFilter::erode(TWO)),
    ("ImageFilter::matrix(ColorMatrix::grayscale())", || {
        ImageFilter::matrix(ColorMatrix::grayscale())
    }),
    ("ImageFilter::Compose([blur, grayscale])", || {
        ImageFilter::Compose(vec![
            ImageFilter::blur(TWO),
            ImageFilter::matrix(ColorMatrix::grayscale()),
        ])
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "image-filtered",
    title: "ImageFiltered",
    summary: "Filters the picture its child paints as one image: a blur, a morphology, a chain.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A filter of each kind over two boxes and a word",
            build: || {
                stage::cases(264.0, &FILTERS, |filter| {
                    on_ground(ImageFiltered::new(filter()))
                })
            },
        },
        Story {
            name: "A blur of 4 switched on and off",
            build: || {
                stage::cases(
                    264.0,
                    &[(".enabled(true)", true), (".enabled(false)", false)],
                    |enabled| {
                        on_ground(ImageFiltered::new(ImageFilter::blur(FOUR)).enabled(enabled))
                    },
                )
            },
        },
        Story {
            name: "A blur of 4 in each tile mode: what it reads past the edge of the clip",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        ("TileMode::Decal", TileMode::Decal),
                        ("TileMode::Clamp", TileMode::Clamp),
                        ("TileMode::Mirror", TileMode::Mirror),
                        ("TileMode::Repeat", TileMode::Repeat),
                    ],
                    |tile_mode| {
                        on_ground(ImageFiltered::new(ImageFilter::blur_with_tile_mode(
                            FOUR, FOUR, tile_mode,
                        )))
                    },
                )
            },
        },
        Story {
            name: "A magnifier of 1.5 about the top left of the box and about its center",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        (".alignment(Alignment::TOP_LEFT)", Alignment::TOP_LEFT),
                        (".alignment(Alignment::CENTER)", Alignment::CENTER),
                    ],
                    |alignment| {
                        let magnifier = ImageFilter::try_magnify(Point::ZERO, 1.5).expect(
                            "BUG: a finite focal point and a scale of 1.5 make a magnifier",
                        );
                        on_ground(ImageFiltered::new(magnifier).alignment(alignment))
                    },
                )
            },
        },
    ],
};
