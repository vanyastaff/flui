//! The boxes the stories lay out: a story about layout shows where a box of a
//! known size ends up inside an area of a known size.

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
/// on whatever box it is put in: in a [`window`] the outer 24 of it on every side lies outside.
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
