use flui::foundation::TextDirection;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(ListBody);

/// Three boxes 40, 24 and 32 along the body's main axis, which shows the order.
fn boxes(axis: Axis) -> Vec<BoxedView> {
    [
        (swatch::SUBJECT, 40.0),
        (swatch::OTHER, 24.0),
        (swatch::SUBJECT, 32.0),
    ]
    .into_iter()
    .map(|(color, extent)| match axis {
        Axis::Horizontal => SizedBox::width(extent)
            .child(ColoredBox::new(color))
            .boxed(),
        Axis::Vertical => SizedBox::height(extent)
            .child(ColoredBox::new(color))
            .boxed(),
    })
    .collect::<Vec<BoxedView>>()
}

/// A body along `axis` in an area 120 by 120, bounded across the axis and unbounded along it,
/// as a body expects.
fn body(axis: Axis, reverse: bool) -> BoxedView {
    let across = match axis {
        Axis::Horizontal => Axis::Vertical,
        Axis::Vertical => Axis::Horizontal,
    };
    stage::left(
        SizedBox::new(120.0, 120.0).child(
            ColoredBox::new(swatch::GROUND).child(
                UnconstrainedBox::new()
                    .constrained_axis(across)
                    .alignment(Alignment::TOP_LEFT)
                    .child(ListBody::new(boxes(axis)).main_axis(axis).reverse(reverse)),
            ),
        ),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "list-body",
    title: "ListBody",
    summary: "Lays its children out one after another along an axis, each stretched across it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Each main axis",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("main_axis(Axis::Vertical)", Axis::Vertical),
                        ("main_axis(Axis::Horizontal)", Axis::Horizontal),
                    ],
                    |axis| body(axis, false),
                )
            },
        },
        Story {
            name: "Reversed along each axis",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("main_axis(Axis::Vertical).reverse(true)", Axis::Vertical),
                        (
                            "main_axis(Axis::Horizontal).reverse(true)",
                            Axis::Horizontal,
                        ),
                    ],
                    |axis| body(axis, true),
                )
            },
        },
        Story {
            name: "A horizontal body under each text direction",
            build: || {
                stage::cases(
                    176.0,
                    &[
                        ("TextDirection::Ltr", TextDirection::Ltr),
                        ("TextDirection::Rtl", TextDirection::Rtl),
                    ],
                    |direction| {
                        Directionality::new(direction, body(Axis::Horizontal, false)).boxed()
                    },
                )
            },
        },
    ],
};
