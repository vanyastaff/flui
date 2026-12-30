use flui::prelude::*;
use flui::widgets::ToolbarPageStep;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ToolbarPages);

/// Five commands, more than a narrow room holds on one page.
fn commands() -> ToolbarPages {
    ToolbarPages::new(
        ["Cut", "Copy", "Paste", "Share", "Look up"]
            .into_iter()
            .map(|label| TextButton::new(Text::new(label)).on_pressed(|_| {}).boxed())
            .collect::<Vec<BoxedView>>(),
    )
    .divider(Color::rgb(0xD6, 0xD6, 0xD6), 1.0)
}

pub(super) const PAGE: Page = Page {
    slug: "toolbar-pages",
    title: "ToolbarPages",
    summary: "Lays out a toolbar's commands in pages of one row, with a back and a next button between them.",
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
            name: "Page buttons of its own",
            build: || {
                stage::left(SizedBox::width(200.0).child(commands().page_button(
                    |step, _states, _ctx| {
                        let glyph = match step {
                            ToolbarPageStep::Back => "Earlier",
                            ToolbarPageStep::Next => "Later",
                        };
                        let glyph = Center::new().width_factor(1.0).child(Text::new(glyph));
                        Padding::symmetric(8.0, 0.0).child(glyph).boxed()
                    },
                )))
            },
        },
    ],
};
