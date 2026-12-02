use flui::geometry::Point;
use flui::painting::paint::{BlendMode, ColorAdjustment, ColorMatrix, ImageFilter};
use flui::painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(BackdropFilter, BackdropGroup);

/// A filter as code writes it.
type Filter = fn() -> ImageFilter;

/// Six stripes 32 by 64 of the two swatch colors: what the filters have behind them.
fn stripes() -> BoxedView {
    Row::new(
        (0..6)
            .map(|index| {
                let color = if index % 2 == 0 {
                    swatch::SUBJECT
                } else {
                    swatch::OTHER
                };
                stage::tile(color, 32.0, 64.0).boxed()
            })
            .collect::<Vec<BoxedView>>(),
    )
    .main_axis_size(MainAxisSize::Min)
    .boxed()
}

/// `filter` over a pane `width` by 48 with a line around it, `left` from the left edge of
/// what it lies on and 8 from the top.
fn pane(left: f64, width: f64, filter: BackdropFilter) -> Padding {
    let outline = BoxDecoration::new().set_border(Some(Border::all(BorderSide::new(
        swatch::LINE,
        1.0,
        BorderStyle::Solid,
    ))));
    Padding::only(left, 8.0, 0.0, 0.0)
        .child(SizedBox::new(width, 48.0).child(filter.child(DecoratedBox::new(outline))))
}

/// `filter` over the middle 96 of the stripes.
fn over_stripes(filter: BackdropFilter) -> BoxedView {
    stage::left(Stack::new((stripes(), pane(48.0, 96.0, filter))))
}

/// A filter of each kind, one color adjustment standing for the nine.
const FILTERS: [(&str, Filter); 8] = [
    ("ImageFilter::blur(4.0)", || ImageFilter::blur(4.0)),
    ("ImageFilter::blur_directional(8.0, 0.0)", || {
        ImageFilter::blur_directional(8.0, 0.0)
    }),
    ("ImageFilter::dilate(4.0)", || ImageFilter::dilate(4.0)),
    ("ImageFilter::erode(4.0)", || ImageFilter::erode(4.0)),
    ("ImageFilter::matrix(ColorMatrix::grayscale())", || {
        ImageFilter::matrix(ColorMatrix::grayscale())
    }),
    ("ImageFilter::color_adjust(Invert(1.0))", || {
        ImageFilter::color_adjust(ColorAdjustment::Invert(1.0))
    }),
    ("ImageFilter::try_magnify(center, 2.0)", || {
        ImageFilter::try_magnify(Point::new(48.0, 24.0), 2.0)
            .expect("BUG: a finite focal point and a scale of 2 make a magnifier")
    }),
    ("ImageFilter::Compose([blur, grayscale])", || {
        ImageFilter::Compose(vec![
            ImageFilter::blur(4.0),
            ImageFilter::matrix(ColorMatrix::grayscale()),
        ])
    }),
];

/// Every blend mode.
const BLEND_MODES: [(&str, BlendMode); 29] = [
    ("BlendMode::Clear", BlendMode::Clear),
    ("BlendMode::Src", BlendMode::Src),
    ("BlendMode::Dst", BlendMode::Dst),
    ("BlendMode::SrcOver", BlendMode::SrcOver),
    ("BlendMode::DstOver", BlendMode::DstOver),
    ("BlendMode::SrcIn", BlendMode::SrcIn),
    ("BlendMode::DstIn", BlendMode::DstIn),
    ("BlendMode::SrcOut", BlendMode::SrcOut),
    ("BlendMode::DstOut", BlendMode::DstOut),
    ("BlendMode::SrcATop", BlendMode::SrcATop),
    ("BlendMode::DstATop", BlendMode::DstATop),
    ("BlendMode::Xor", BlendMode::Xor),
    ("BlendMode::Plus", BlendMode::Plus),
    ("BlendMode::Modulate", BlendMode::Modulate),
    ("BlendMode::Screen", BlendMode::Screen),
    ("BlendMode::Overlay", BlendMode::Overlay),
    ("BlendMode::Darken", BlendMode::Darken),
    ("BlendMode::Lighten", BlendMode::Lighten),
    ("BlendMode::ColorDodge", BlendMode::ColorDodge),
    ("BlendMode::ColorBurn", BlendMode::ColorBurn),
    ("BlendMode::HardLight", BlendMode::HardLight),
    ("BlendMode::SoftLight", BlendMode::SoftLight),
    ("BlendMode::Difference", BlendMode::Difference),
    ("BlendMode::Exclusion", BlendMode::Exclusion),
    ("BlendMode::Multiply", BlendMode::Multiply),
    ("BlendMode::Hue", BlendMode::Hue),
    ("BlendMode::Saturation", BlendMode::Saturation),
    ("BlendMode::Color", BlendMode::Color),
    ("BlendMode::Luminosity", BlendMode::Luminosity),
];

pub(super) const PAGE: Page = Page {
    slug: "backdrop-filter",
    title: "BackdropFilter",
    summary: "Filters what is already painted behind its box, then paints its child over it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A filter of each kind over the middle of six stripes, the pane 96 by 48",
            build: || {
                stage::cases(264.0, &FILTERS, |filter| {
                    over_stripes(BackdropFilter::new(filter()))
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
                        over_stripes(BackdropFilter::new(ImageFilter::blur(4.0)).enabled(enabled))
                    },
                )
            },
        },
        Story {
            name: "Every blend mode of a blur of 4 with what is behind it",
            build: || {
                stage::cases(264.0, &BLEND_MODES, |blend_mode| {
                    over_stripes(BackdropFilter::new(ImageFilter::blur(4.0)).blend_mode(blend_mode))
                })
            },
        },
        Story {
            name: "Two overlapping blurs of 4, each by itself and grouped under a BackdropGroup",
            build: || {
                stage::cases(
                    264.0,
                    &[
                        ("each reads what is behind it", false),
                        ("BackdropGroup and .grouped()", true),
                    ],
                    |grouped| {
                        let blur = || {
                            let filter = BackdropFilter::new(ImageFilter::blur(4.0));
                            if grouped { filter.grouped() } else { filter }
                        };
                        let panes = Stack::new((
                            stripes(),
                            pane(16.0, 96.0, blur()),
                            pane(80.0, 96.0, blur()),
                        ));
                        if grouped {
                            stage::left(BackdropGroup::new(panes))
                        } else {
                            stage::left(panes)
                        }
                    },
                )
            },
        },
    ],
};
