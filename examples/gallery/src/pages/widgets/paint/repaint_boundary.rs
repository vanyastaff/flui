use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(RepaintBoundary);

pub(super) const PAGE: Page = Page {
    slug: "repaint-boundary",
    title: "RepaintBoundary",
    summary: "Paints its child into a layer of its own, so one repaints without the other.",
    shows: SHOWS,
    stories: &[Story {
        name: "A box 48 by 48 in a layer of its own: it looks and lays out as without one",
        build: || {
            stage::cases(
                176.0,
                &[("no boundary", false), ("RepaintBoundary::new()", true)],
                |isolated| {
                    if isolated {
                        stage::ground(
                            72.0,
                            Center::new().child(RepaintBoundary::new().child(stage::subject())),
                        )
                    } else {
                        stage::ground(72.0, Center::new().child(stage::subject()))
                    }
                },
            )
        },
    }],
};
