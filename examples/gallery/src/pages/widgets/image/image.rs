//! `Image::asset` and `Image::network` have no story: an asset is read through the bundle the
//! application declares in `flui.toml`, which the gallery has none of, and a page that fetched
//! a URL whenever it opened would reach the network unasked. `Image::memory`, `Image::file` and
//! `Image::new` decode bytes the gallery holds.

use flui::geometry::Rect;
use flui::painting::paint::ImageRepeat;
use flui::painting::{BoxFit, ImagePlacement};
use flui::prelude::*;
use flui::widgets::MemoryImage;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(Image);

/// A PNG 4 by 2, as a file holds it.
const WIDE: &[u8] = include_bytes!("../../../../assets/wide.png");

/// A PNG 5 by 3, as a file holds it.
const WIDER: &[u8] = include_bytes!("../../../../assets/wider.png");

/// The label of the button that hands the gapless story's images their other bytes.
const NEXT_IMAGE: &str = "Next image";

/// An image whose bytes a press switches, showing or not the old frame while the new decodes.
#[derive(Clone, StatefulView)]
struct Switching {
    gapless: bool,
}

struct Second(Signal<bool>);

impl StatefulView for Switching {
    type State = Second;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Second(ctx.signal(false))
    }
}

impl ViewState<Switching> for Second {
    fn build(&self, view: &Switching, ctx: &dyn BuildContext) -> impl IntoView {
        let second = self.0;
        let (name, bytes) = if second.get(ctx) {
            ("wider.png", WIDER)
        } else {
            ("wide.png", WIDE)
        };
        Column::new((
            OutlinedButton::new(Text::new(NEXT_IMAGE))
                .on_pressed(move |ctx| second.update(ctx, |second| *second = !*second)),
            Text::new(format!("Decoding {name}")),
            boxed(
                Image::memory(bytes)
                    .fit(BoxFit::Fill)
                    .gapless_playback(view.gapless),
            ),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
    }
}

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
            build: || stage::cases(176.0, &FITS, |fit| boxed(checker().fit(fit))),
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
            name: "A color blended over the image in every mode",
            build: || {
                stage::cases(176.0, &stage::BLEND_MODES, |mode| {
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
            name: "The image, its inversion, and a color inverted after it is blended",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        (".invert_colors(false)", (None, false)),
                        (".invert_colors(true)", (None, true)),
                        (".color(..).invert_colors(true)", (Some(swatch::LINE), true)),
                    ],
                    |(color, inverted)| {
                        let image = checker().fit(BoxFit::Fill).invert_colors(inverted);
                        boxed(match color {
                            Some(color) => image.color(color),
                            None => image,
                        })
                    },
                )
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
        Story {
            name: "Bytes of a PNG 4 by 2 and of one 5 by 3, decoded by Image::memory",
            build: || {
                stage::cases(
                    176.0,
                    &[("wide.png", WIDE), ("wider.png", WIDER)],
                    |bytes| boxed(Image::memory(bytes).fit(BoxFit::Fill)),
                )
            },
        },
        Story {
            name: "The same bytes read from a file and handed over as a provider",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("Image::file(..)", true),
                        ("Image::new(MemoryImage::new(..))", false),
                    ],
                    |file| {
                        let image = if file {
                            Image::file(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/wide.png"))
                        } else {
                            Image::new(MemoryImage::new(WIDE))
                        };
                        boxed(image.fit(BoxFit::Fill))
                    },
                )
            },
        },
        Story {
            name: "A placement set whole, fitted or sliced",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        (
                            "ImagePlacement::fitted(Contain, BOTTOM_RIGHT)",
                            ImagePlacement::fitted(BoxFit::Contain, Alignment::BOTTOM_RIGHT),
                        ),
                        (
                            "ImagePlacement::sliced(..)",
                            ImagePlacement::sliced(Rect::from_ltwh(1.0, 1.0, 2.0, 2.0)),
                        ),
                    ],
                    |placement| boxed(checker().placement(placement)),
                )
            },
        },
        Story {
            name: "New bytes at a press, with the old frame cleared and kept",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        (".gapless_playback(false)", false),
                        (".gapless_playback(true)", true),
                    ],
                    |gapless| Switching { gapless }.boxed(),
                )
            },
        },
    ],
};
