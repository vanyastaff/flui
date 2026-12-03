use flui::platform::SystemUiOverlayStyle;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(AnnotatedRegion);

pub(super) const PAGE: Page = Page {
    slug: "annotated-region",
    title: "AnnotatedRegion",
    summary: "Attaches a value to the box of its child for whoever reads the painted scene.",
    shows: SHOWS,
    stories: &[Story {
        name: "A box that asks for each style of the system bars when it is under them",
        build: || {
            stage::cases(
                232.0,
                &[
                    ("SystemUiOverlayStyle::Light", SystemUiOverlayStyle::Light),
                    ("SystemUiOverlayStyle::Dark", SystemUiOverlayStyle::Dark),
                ],
                |style| {
                    stage::left(AnnotatedRegion::new(
                        style,
                        stage::tile(swatch::SUBJECT, 96.0, 48.0),
                    ))
                },
            )
        },
    }],
};
