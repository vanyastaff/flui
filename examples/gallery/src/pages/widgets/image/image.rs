use flui::geometry::Rect;
use flui::painting::BoxFit;
use flui::painting::paint::{BlendMode, ImageRepeat};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Image);

/// The checkerboard, decoded already.
fn checker() -> Image {
    Image::from_image(stage::checker())
}

/// `image` filling a box 96 by 64.
fn boxed(image: Image) -> BoxedView {
    stage::window(image)
}

/// Every way an image fits its box.
const FITS: [(&str, BoxFit); 7] = [
    ("BoxFit::Fill", BoxFit::Fill),
    ("BoxFit::Contain", BoxFit::Contain),
    ("BoxFit::Cover", BoxFit::Cover),
    ("BoxFit::FitWidth", BoxFit::FitWidth),
    ("BoxFit::FitHeight", BoxFit::FitHeight),
    ("BoxFit::None", BoxFit::None),
    ("BoxFit::ScaleDown", BoxFit::ScaleDown),
];

/// Every way an image repeats past its own size.
const REPEATS: [(&str, ImageRepeat); 4] = [
    ("ImageRepeat::NoRepeat", ImageRepeat::NoRepeat),
    ("ImageRepeat::Repeat", ImageRepeat::Repeat),
    ("ImageRepeat::RepeatX", ImageRepeat::RepeatX),
    ("ImageRepeat::RepeatY", ImageRepeat::RepeatY),
];

/// Blend modes of a color over the image, one of each kind.
const BLENDS: [(&str, BlendMode); 4] = [
    ("BlendMode::SrcIn", BlendMode::SrcIn),
    ("BlendMode::Modulate", BlendMode::Modulate),
    ("BlendMode::Multiply", BlendMode::Multiply),
    ("BlendMode::Color", BlendMode::Color),
];

pub(super) const PAGE: Page = Page {
    slug: "image",
    title: "Image",
    summary: "Shows a picture from memory, a file, an asset or the network, fitted to its box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A decoded image 4 by 4 at its own size",
            build: || stage::left(checker()),
        },
        Story {
            name: "A width of 64 and a height of 32 asked of it",
            build: || stage::left(checker().width(64.0).height(32.0)),
        },
        Story {
            name: "Every fit of the image in a box 96 by 64",
            build: || {
                stage::cases(176.0, &FITS, |fit| {
                    boxed(Image::from_image(stage::checker()).fit(fit))
                })
            },
        },
        Story {
            name: "Every alignment of the image at its own size",
            build: || {
                stage::cases(176.0, &stage::ALIGNMENTS, |alignment| {
                    boxed(checker().fit(BoxFit::None).alignment(alignment))
                })
            },
        },
        Story {
            name: "Every repeat of the image past its own size",
            build: || {
                stage::cases(176.0, &REPEATS, |repeat| {
                    boxed(checker().fit(BoxFit::None).repeat(repeat))
                })
            },
        },
        Story {
            name: "A color blended over the image in each kind of mode",
            build: || {
                stage::cases(176.0, &BLENDS, |mode| {
                    boxed(
                        checker()
                            .fit(BoxFit::Fill)
                            .color(swatch::LINE)
                            .color_blend_mode(mode),
                    )
                })
            },
        },
        Story {
            name: "Opacities of 1, 0.5 and 0.2",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        (".opacity(1.0)", 1.0),
                        (".opacity(0.5)", 0.5),
                        (".opacity(0.2)", 0.2),
                    ],
                    |opacity| boxed(checker().fit(BoxFit::Fill).opacity(opacity)),
                )
            },
        },
        Story {
            name: "A center slice: the middle 2 by 2 stretches, the edges keep their size",
            build: || {
                boxed(
                    checker()
                        .fit(BoxFit::Fill)
                        .center_slice(Rect::from_ltwh(1.0, 1.0, 2.0, 2.0)),
                )
            },
        },
    ],
};
