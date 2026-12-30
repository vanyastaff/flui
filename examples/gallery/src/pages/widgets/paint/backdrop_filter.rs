use flui::geometry::Point;
use flui::painting::paint::{
    ColorAdjustment, ColorMatrix, CornerCurve, FilterLength, GlassLens, ImageFilter, RimLight,
    UnitAmount,
};
use flui::painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(BackdropFilter, BackdropGroup);

/// The sigma or the radius of most filters here.
const FOUR: FilterLength = FilterLength::new(4.0);

const EIGHT: FilterLength = FilterLength::new(8.0);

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
    ("ImageFilter::blur(FOUR)", || ImageFilter::blur(FOUR)),
    (
        "ImageFilter::blur_directional(EIGHT, FilterLength::ZERO)",
        || ImageFilter::blur_directional(EIGHT, FilterLength::ZERO),
    ),
    ("ImageFilter::dilate(FOUR)", || ImageFilter::dilate(FOUR)),
    ("ImageFilter::erode(FOUR)", || ImageFilter::erode(FOUR)),
    ("ImageFilter::matrix(ColorMatrix::grayscale())", || {
        ImageFilter::matrix(ColorMatrix::grayscale())
    }),
    ("ImageFilter::color_adjust(Invert(UnitAmount::ONE))", || {
        ImageFilter::color_adjust(ColorAdjustment::Invert(UnitAmount::ONE))
    }),
    ("ImageFilter::try_magnify(center, 2.0)", || {
        ImageFilter::try_magnify(Point::new(48.0, 24.0), 2.0)
            .expect("BUG: a finite focal point and a scale of 2 make a magnifier")
    }),
    ("ImageFilter::Compose([blur, grayscale])", || {
        ImageFilter::Compose(vec![
            ImageFilter::blur(FOUR),
            ImageFilter::matrix(ColorMatrix::grayscale()),
        ])
    }),
];

/// A pane of glass as code writes it.
type Glass = fn() -> BackdropFilter;

/// What a lens adds to a filter: the bend of its rim alone, over a blur, with colours that part, with
/// more light, with round corners.
const LENSES: [(&str, Glass); 5] = [
    ("blur of 0, .lens(rim())", || {
        BackdropFilter::new(ImageFilter::blur(FilterLength::ZERO)).lens(rim())
    }),
    ("blur of 2, .lens(rim())", || {
        BackdropFilter::new(ImageFilter::blur(FilterLength::new(2.0))).lens(rim())
    }),
    (".lens(rim().dispersion(UnitAmount::new(0.3)))", || {
        BackdropFilter::new(ImageFilter::blur(FilterLength::ZERO))
            .lens(rim().dispersion(UnitAmount::new(0.3)))
    }),
    (".lens(rim().light(RimLight::DEFAULT.strength(..)))", || {
        let light = RimLight::DEFAULT
            .strength(UnitAmount::ONE)
            .width(FilterLength::new(3.0));
        BackdropFilter::new(ImageFilter::blur(FilterLength::ZERO)).lens(rim().light(light))
    }),
    (".lens(rim().curve(CornerCurve::Circular))", || {
        BackdropFilter::new(ImageFilter::blur(FilterLength::ZERO))
            .lens(rim().curve(CornerCurve::Circular))
    }),
];

/// A lens for a pane 48 high.
fn rim() -> GlassLens {
    GlassLens::new(20.0)
        .bevel(FilterLength::new(14.0))
        .depth(FilterLength::new(22.0))
}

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
            name: "A pane of glass: a lens bends what is behind its rim and lights its edge",
            build: || {
                stage::cases(264.0, &LENSES, |glass| {
                    let pane = SizedBox::new(144.0, 48.0).child(glass().child(SizedBox::shrink()));
                    stage::left(Stack::new((
                        stripes(),
                        Padding::only(24.0, 8.0, 0.0, 0.0).child(pane),
                    )))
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
                        over_stripes(BackdropFilter::new(ImageFilter::blur(FOUR)).enabled(enabled))
                    },
                )
            },
        },
        Story {
            name: "Every blend mode of a blur of 4 with what is behind it",
            build: || {
                stage::cases(264.0, &stage::BLEND_MODES, |blend_mode| {
                    over_stripes(
                        BackdropFilter::new(ImageFilter::blur(FOUR)).blend_mode(blend_mode),
                    )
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
                            let filter = BackdropFilter::new(ImageFilter::blur(FOUR));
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
