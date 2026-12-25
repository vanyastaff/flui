use flui::painting::paint::{BlendMode, ColorFilter};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(ColorFiltered);

/// A box of each swatch color with a word between them, and a part of the second clear.
fn picture() -> BoxedView {
    Row::new((
        stage::tile(swatch::SUBJECT, 48.0, 48.0).boxed(),
        Text::new("Sold out").boxed(),
        Opacity::new(0.5)
            .child(stage::tile(swatch::OTHER, 48.0, 48.0))
            .boxed(),
    ))
    .main_axis_size(MainAxisSize::Min)
    .spacing(8.0)
    .boxed()
}

/// `filter` over the picture, inside a clip of its own: a filter that colors clear pixels fills
/// the nearest one.
fn filtered(filter: ColorFilter) -> BoxedView {
    stage::left(ClipRect::new().child(ColorFiltered::new(filter).child(picture())))
}

pub(super) const PAGE: Page = Page {
    slug: "color-filtered",
    title: "ColorFiltered",
    summary: "Recolors every pixel its child paints, through one color filter.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The matrices and the transfer curves over two boxes and a word",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        ("ColorFilter::grayscale()", ColorFilter::grayscale()),
                        ("ColorFilter::sepia()", ColorFilter::sepia()),
                        ("ColorFilter::invert()", ColorFilter::invert()),
                        (
                            "ColorFilter::linear_to_srgb_gamma()",
                            ColorFilter::linear_to_srgb_gamma(),
                        ),
                        (
                            "ColorFilter::srgb_to_linear_gamma()",
                            ColorFilter::srgb_to_linear_gamma(),
                        ),
                    ],
                    filtered,
                )
            },
        },
        Story {
            name: "The line color blended into the same picture, in every blend mode",
            build: || {
                stage::cases(264.0, &stage::BLEND_MODES, |mode: BlendMode| {
                    filtered(ColorFilter::mode(swatch::LINE.with_alpha(128), mode))
                })
            },
        },
    ],
};
