use flui::geometry::Offset;
use flui::painting::paint::ImageRepeat;
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
    DecorationImage, Gradient, LinearGradient, RadialGradient, SweepGradient,
};
use flui::painting::{BoxFit, BoxShape};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(DecoratedBox);

/// A decoration as code writes it.
type Decoration = fn() -> BoxDecoration;

/// A line of the border color, `width` wide.
fn line(width: f64) -> BorderSide {
    BorderSide::new(swatch::LINE, width, BorderStyle::Solid)
}

/// The two colors a gradient runs between.
fn ramp() -> [Color; 2] {
    [swatch::SUBJECT, swatch::OTHER]
}

/// `decoration` on a box 96 by 64, with room around it for a shadow.
fn decorated(decoration: BoxDecoration) -> BoxedView {
    stage::window(DecoratedBox::new(decoration))
}

/// Each part of a decoration by itself, but its gradient and its image, which have stories of
/// their own.
const PARTS: [(&str, Decoration); 6] = [
    ("with_color(..)", || {
        BoxDecoration::with_color(swatch::SUBJECT)
    }),
    ("set_border(Border::all(..))", || {
        BoxDecoration::new().set_border(Some(Border::all(line(4.0))))
    }),
    ("set_border_radius(circular(16.0))", || {
        BoxDecoration::with_color(swatch::SUBJECT)
            .set_border_radius(Some(BorderRadius::circular(16.0)))
    }),
    ("set_box_shadow(..)", || {
        BoxDecoration::with_color(swatch::GROUND).set_box_shadow(Some(vec![BoxShadow::new(
            Color::rgba(0, 0, 0, 96),
            Offset::new(0.0, 4.0),
            8.0,
            0.0,
        )]))
    }),
    ("set_shape(BoxShape::Circle)", || {
        BoxDecoration::with_color(swatch::SUBJECT).set_shape(BoxShape::Circle)
    }),
    ("border, radius and shadow together", || {
        BoxDecoration::with_color(swatch::GROUND)
            .set_border(Some(Border::all(line(2.0))))
            .set_border_radius(Some(BorderRadius::circular(12.0)))
            .set_box_shadow(Some(vec![BoxShadow::new(
                Color::rgba(0, 0, 0, 96),
                Offset::new(0.0, 4.0),
                8.0,
                0.0,
            )]))
    }),
];

/// Each kind of gradient.
const GRADIENTS: [(&str, Decoration); 3] = [
    ("Gradient::Linear(horizontal)", || {
        BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::horizontal(ramp())))
    }),
    ("Gradient::Radial(centered)", || {
        BoxDecoration::with_gradient(Gradient::Radial(RadialGradient::centered(0.5, ramp())))
    }),
    ("Gradient::Sweep(centered)", || {
        BoxDecoration::with_gradient(Gradient::Sweep(SweepGradient::centered(ramp())))
    }),
];

/// A border in each of its styles, and in a gradient.
const BORDERS: [(&str, Decoration); 4] = [
    ("BorderStyle::Dashed", || {
        BoxDecoration::new()
            .set_border(Some(Border::all(line(2.0).with_style(BorderStyle::Dashed))))
            .set_border_radius(Some(BorderRadius::circular(12.0)))
    }),
    ("BorderStyle::Dotted", || {
        BoxDecoration::new()
            .set_border(Some(Border::all(line(3.0).with_style(BorderStyle::Dotted))))
    }),
    ("set_border_gradient(..)", || {
        BoxDecoration::new()
            .set_border(Some(Border::all(line(4.0))))
            .set_border_radius(Some(BorderRadius::circular(12.0)))
            .set_border_gradient(Some(Gradient::Linear(LinearGradient::horizontal(ramp()))))
    }),
    ("dashes in a gradient", || {
        BoxDecoration::new()
            .set_shape(BoxShape::Circle)
            .set_border(Some(Border::all(line(3.0).with_style(BorderStyle::Dashed))))
            .set_border_gradient(Some(Gradient::Linear(LinearGradient::horizontal(ramp()))))
    }),
];

/// The checkerboard as a decoration image.
fn checker() -> DecorationImage {
    DecorationImage::new(stage::checker())
}

/// A decoration's image at its default placement, and moved by each of its settings.
const IMAGES: [(&str, Decoration); 7] = [
    ("with_image(..)", || BoxDecoration::with_image(checker())),
    (".with_fit(BoxFit::Fill)", || {
        BoxDecoration::with_image(checker().with_fit(BoxFit::Fill))
    }),
    (".with_alignment(Alignment::BOTTOM_RIGHT)", || {
        BoxDecoration::with_image(checker().with_alignment(Alignment::BOTTOM_RIGHT))
    }),
    (".with_repeat(ImageRepeat::RepeatX)", || {
        BoxDecoration::with_image(checker().with_repeat(ImageRepeat::RepeatX))
    }),
    (".with_repeat(ImageRepeat::RepeatY)", || {
        BoxDecoration::with_image(checker().with_repeat(ImageRepeat::RepeatY))
    }),
    (".with_repeat(ImageRepeat::Repeat)", || {
        BoxDecoration::with_image(checker().with_repeat(ImageRepeat::Repeat))
    }),
    (".with_opacity(0.5)", || {
        BoxDecoration::with_image(checker().with_fit(BoxFit::Fill).with_opacity(0.5))
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "decorated-box",
    title: "DecoratedBox",
    summary: "Paints a decoration, a fill, a border, corners, a shadow, a gradient or an image, on its box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The fill, border, corners, shadow and shape of a decoration on a box 96 by 64",
            build: || stage::cases(200.0, &PARTS, |decoration| decorated(decoration())),
        },
        Story {
            name: "Each kind of gradient between the two swatch colors",
            build: || stage::cases(200.0, &GRADIENTS, |decoration| decorated(decoration())),
        },
        Story {
            name: "A 4 by 4 checkerboard image, placed by each setting, on a box 96 by 64",
            build: || stage::cases(200.0, &IMAGES, |decoration| decorated(decoration())),
        },
        Story {
            name: "A half clear fill behind a child 48 by 48 and in front of it",
            build: || {
                stage::cases(
                    200.0,
                    &[("DecoratedBox::new(..)", false), (".foreground()", true)],
                    |foreground| {
                        let decoration = BoxDecoration::with_color(swatch::OTHER.with_alpha(128));
                        let boxed = DecoratedBox::new(decoration);
                        let boxed = if foreground {
                            boxed.foreground()
                        } else {
                            boxed
                        };
                        stage::left(boxed.child(Padding::all(12.0).child(stage::subject())))
                    },
                )
            },
        },
        Story {
            name: "A border of dashes, of dots and in a gradient",
            build: || stage::cases(200.0, &BORDERS, |decoration| decorated(decoration())),
        },
    ],
};
