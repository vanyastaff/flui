use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ToolbarItems);

/// Five commands, more than a narrow room holds.
fn commands() -> ToolbarItems {
    ToolbarItems::new(
        ["Cut", "Copy", "Paste", "Share", "Look up"]
            .into_iter()
            .map(|label| TextButton::new(Text::new(label)).on_pressed(|_| {}).boxed())
            .collect::<Vec<BoxedView>>(),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "toolbar-items",
    title: "ToolbarItems",
    summary: "Lays out a toolbar's commands in a row, and puts the ones that do not fit behind an overflow button.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "In rooms 480, 240 and 160 wide",
            build: || {
                stage::cases(
                    480.0,
                    &[("480", 480.0), ("240", 240.0), ("160", 160.0)],
                    |width| stage::left(SizedBox::width(width).child(commands())),
                )
            },
        },
        Story {
            name: "An overflow button of its own",
            build: || {
                stage::left(SizedBox::width(240.0).child(commands().overflow_button(
                    |controller, _ctx| {
                        let controller = controller.clone();
                        let label = if controller.is_expanded() {
                            "Back to the row"
                        } else {
                            "The rest"
                        };
                        OutlinedButton::new(Text::new(label))
                            .on_pressed(move |_| controller.toggle())
                            .boxed()
                    },
                )))
            },
        },
    ],
};
