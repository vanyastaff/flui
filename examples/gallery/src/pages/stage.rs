//! The boxes the stories lay out: a story about layout shows where a box of a
//! known size ends up inside an area of a known size.

use flui::geometry::{Point, Radius, Size};
use flui::painting::paint::{BlendMode, Path};
use flui::painting::styling::{BorderRadius, BorderRadiusExt};
use flui::prelude::*;

use super::swatch;

/// An area `height` tall and as wide as the page, with `child` laid out in it.
pub(crate) fn ground(height: f64, child: impl IntoView) -> BoxedView {
    SizedBox::height(height)
        .child(ColoredBox::new(swatch::GROUND).child(child))
        .boxed()
}

/// A box of `color`, `width` by `height`.
pub(crate) fn tile(color: Color, width: f64, height: f64) -> SizedBox {
    SizedBox::new(width, height).child(ColoredBox::new(color))
}

/// `child` at its own size, at the left of the page.
pub(crate) fn left(child: impl IntoView) -> BoxedView {
    Align::new(Alignment::CENTER_LEFT).child(child).boxed()
}

/// The box a story is about, 48 by 48.
pub(crate) fn subject() -> SizedBox {
    tile(swatch::SUBJECT, 48.0, 48.0)
}

/// A box of the subject's color, `width` by `height`, with a 12 by 12
/// square of the ground's color at its top-left corner, so that a turn or
/// a mirror of it shows.
pub(crate) fn marked(width: f64, height: f64) -> BoxedView {
    Stack::new((
        tile(swatch::SUBJECT, width, height),
        tile(swatch::GROUND, 12.0, 12.0),
    ))
    .boxed()
}

/// A box 96 by 64 at the left of the page with `child` filling it, and room around it for
/// what `child` paints outside.
pub(crate) fn window(child: impl IntoView) -> BoxedView {
    Padding::all(24.0)
        .child(left(SizedBox::new(96.0, 64.0).child(child)))
        .boxed()
}

/// A box 144 by 96 of the subject's color around one 72 by 40 of the other color, centered
/// on whatever box it is put in: in a [`window`] 24 of it lies outside on the left and on the
/// right, and 16 above and below.
pub(crate) fn spilling() -> BoxedView {
    OverflowBox::new()
        .max_width(144.0)
        .max_height(96.0)
        .child(
            ColoredBox::new(swatch::SUBJECT).child(Center::new().child(tile(
                swatch::OTHER,
                72.0,
                40.0,
            ))),
        )
        .boxed()
}

/// Every clip behavior.
pub(crate) const CLIPS: [(&str, Clip); 4] = [
    ("Clip::None", Clip::None),
    ("Clip::HardEdge", Clip::HardEdge),
    ("Clip::AntiAlias", Clip::AntiAlias),
    ("Clip::AntiAliasWithSaveLayer", Clip::AntiAliasWithSaveLayer),
];

/// A triangle with its base on the bottom edge of a box of `size` and its apex at the middle
/// of the top edge.
pub(crate) fn triangle(size: Size) -> Path {
    Path::polygon(&[
        Point::new(size.width / 2.0, 0.0),
        Point::new(size.width, size.height),
        Point::new(0.0, size.height),
    ])
}

/// Radii as code writes them.
pub(crate) type Radii = fn() -> BorderRadius;

/// A circular corner of 24.
fn round() -> Radius<f64> {
    Radius::circular(24.0)
}

/// A corner 40 wide and 12 tall.
fn flat() -> Radius<f64> {
    Radius::elliptical(40.0, 12.0)
}

/// Every constructor of a border radius.
pub(crate) const RADII: [(&str, Radii); 13] = [
    ("BorderRadius::circular(24.0)", || {
        BorderRadius::circular(24.0)
    }),
    ("BorderRadius::elliptical(40.0, 12.0)", || {
        BorderRadius::elliptical(40.0, 12.0)
    }),
    ("BorderRadius::all(elliptical(40.0, 12.0))", || {
        BorderRadius::all(flat())
    }),
    (
        "BorderRadius::only(24, 0, 40 by 12, 0), clockwise from the top left",
        || {
            BorderRadius::only(
                round(),
                Radius::circular(0.0),
                flat(),
                Radius::circular(0.0),
            )
        },
    ),
    ("BorderRadius::top_left_only(circular(24.0))", || {
        BorderRadius::top_left_only(round())
    }),
    ("BorderRadius::top_right_only(circular(24.0))", || {
        BorderRadius::top_right_only(round())
    }),
    ("BorderRadius::bottom_left_only(circular(24.0))", || {
        BorderRadius::bottom_left_only(round())
    }),
    ("BorderRadius::bottom_right_only(circular(24.0))", || {
        BorderRadius::bottom_right_only(round())
    }),
    (
        "BorderRadius::vertical(circular(24.0), elliptical(40.0, 12.0))",
        || BorderRadius::vertical(round(), flat()),
    ),
    (
        "BorderRadius::horizontal(circular(24.0), elliptical(40.0, 12.0))",
        || BorderRadius::horizontal(round(), flat()),
    ),
    ("BorderRadius::top(circular(24.0))", || {
        BorderRadius::top(round())
    }),
    ("BorderRadius::bottom(circular(24.0))", || {
        BorderRadius::bottom(round())
    }),
    (
        "BorderRadius::pill(), clamped to the box",
        BorderRadius::pill,
    ),
];

/// An image 4 by 4 pixels of the subject's and the other swatch color in a checkerboard, with
/// its top-left pixel the ground's color, so that a stretch, a tile or a mirror of it shows.
pub(crate) fn checker() -> flui::painting::paint::Image {
    let pixels = (0..16)
        .flat_map(|index| {
            let (x, y) = (index % 4, index / 4);
            let color = if index == 0 {
                swatch::GROUND
            } else if (x + y) % 2 == 0 {
                swatch::SUBJECT
            } else {
                swatch::OTHER
            };
            color.to_rgba8()
        })
        .collect::<Vec<u8>>();
    flui::painting::paint::Image::from_rgba8(4, 4, pixels)
}

/// The nine alignments of a box's corners, edges and center.
pub(crate) const ALIGNMENTS: [(&str, Alignment); 9] = [
    ("Alignment::TOP_LEFT", Alignment::TOP_LEFT),
    ("Alignment::TOP_CENTER", Alignment::TOP_CENTER),
    ("Alignment::TOP_RIGHT", Alignment::TOP_RIGHT),
    ("Alignment::CENTER_LEFT", Alignment::CENTER_LEFT),
    ("Alignment::CENTER", Alignment::CENTER),
    ("Alignment::CENTER_RIGHT", Alignment::CENTER_RIGHT),
    ("Alignment::BOTTOM_LEFT", Alignment::BOTTOM_LEFT),
    ("Alignment::BOTTOM_CENTER", Alignment::BOTTOM_CENTER),
    ("Alignment::BOTTOM_RIGHT", Alignment::BOTTOM_RIGHT),
];

/// Every way a flex lays its children out along its main axis.
pub(crate) const MAIN_AXIS_ALIGNMENTS: [(&str, MainAxisAlignment); 6] = [
    ("MainAxisAlignment::Start", MainAxisAlignment::Start),
    ("MainAxisAlignment::End", MainAxisAlignment::End),
    ("MainAxisAlignment::Center", MainAxisAlignment::Center),
    (
        "MainAxisAlignment::SpaceBetween",
        MainAxisAlignment::SpaceBetween,
    ),
    (
        "MainAxisAlignment::SpaceAround",
        MainAxisAlignment::SpaceAround,
    ),
    (
        "MainAxisAlignment::SpaceEvenly",
        MainAxisAlignment::SpaceEvenly,
    ),
];

/// Every way a flex places its children across its main axis, but the
/// baseline, which needs children with text.
pub(crate) const CROSS_AXIS_ALIGNMENTS: [(&str, CrossAxisAlignment); 4] = [
    ("CrossAxisAlignment::Start", CrossAxisAlignment::Start),
    ("CrossAxisAlignment::End", CrossAxisAlignment::End),
    ("CrossAxisAlignment::Center", CrossAxisAlignment::Center),
    ("CrossAxisAlignment::Stretch", CrossAxisAlignment::Stretch),
];

/// Every value of one option, each built by `build` in a cell `cell_width`
/// wide under a caption that names the value as code writes it. The cells
/// run left to right and wrap, and a run lines its cells up at the bottom,
/// so a caption that takes two lines does not shift its cell's area.
///
/// A caption is written as code (`BoxFit::Cover`), not in a story
/// heading's words, since the page test finds each heading by its text.
pub(crate) fn cases<T: Copy>(
    cell_width: f64,
    values: &[(&'static str, T)],
    build: impl Fn(T) -> BoxedView,
) -> BoxedView {
    Wrap::new(
        values
            .iter()
            .map(|&(caption, value)| {
                SizedBox::width(cell_width)
                    .child(
                        Column::new((Text::new(caption), build(value)))
                            .main_axis_size(MainAxisSize::Min)
                            .cross_axis_alignment(CrossAxisAlignment::Stretch)
                            .spacing(4.0),
                    )
                    .boxed()
            })
            .collect::<Vec<BoxedView>>(),
    )
    .spacing(12.0)
    .run_spacing(12.0)
    .cross_axis_alignment(WrapCrossAlignment::End)
    .boxed()
}

/// Every blend mode.
pub(crate) const BLEND_MODES: [(&str, BlendMode); 29] = [
    ("BlendMode::Clear", BlendMode::Clear),
    ("BlendMode::Src", BlendMode::Src),
    ("BlendMode::Dst", BlendMode::Dst),
    ("BlendMode::SrcOver", BlendMode::SrcOver),
    ("BlendMode::DstOver", BlendMode::DstOver),
    ("BlendMode::SrcIn", BlendMode::SrcIn),
    ("BlendMode::DstIn", BlendMode::DstIn),
    ("BlendMode::SrcOut", BlendMode::SrcOut),
    ("BlendMode::DstOut", BlendMode::DstOut),
    ("BlendMode::SrcAtop", BlendMode::SrcAtop),
    ("BlendMode::DstAtop", BlendMode::DstAtop),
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
