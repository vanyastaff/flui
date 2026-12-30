//! Words that show beside a view of Material.

use flui::material::IconButton;
use flui::prelude::*;
use flui::widgets::IconData;

use crate::page::{Family, Page, Story};
use crate::pages::stage;

shows!(Tooltip);

/// The family's heading on the home and its pages.
pub(super) const FAMILY: Family = Family {
    title: "Tooltip",
    pages: &[&PAGE],
};

/// The bin of the Material icon font.
fn bin() -> IconData {
    IconData::new(0xE872).with_font_family("Material Icons")
}

const PAGE: Page = Page {
    slug: "tooltip",
    title: "Tooltip",
    summary: "A short text that names or explains a view while the user is on it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Names an icon button",
            build: || {
                stage::left(
                    IconButton::new(Icon::new(bin()))
                        .tooltip("Delete")
                        .on_pressed(|_ctx| {}),
                )
            },
        },
        Story {
            name: "Explains a text, over two lines",
            build: || {
                stage::left(Tooltip::new(
                    "The copy on the server is a minute old",
                    Text::new("Synced"),
                ))
            },
        },
    ],
};
