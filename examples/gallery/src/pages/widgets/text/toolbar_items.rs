use flui::prelude::*;
use flui::widgets::ToolbarItemsController;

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

/// A toolbar the story expands through a controller it holds, from a button outside it.
#[derive(Clone, StatefulView)]
struct Steered;

struct Held(ToolbarItemsController);

impl StatefulView for Steered {
    type State = Held;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        Held(ToolbarItemsController::new())
    }
}

impl ViewState<Steered> for Held {
    fn build(&self, _view: &Steered, _ctx: &dyn BuildContext) -> impl IntoView {
        let controller = self.0.clone();
        Column::new((
            FilledButton::new(Text::new("Expand or collapse from outside"))
                .on_pressed(move |_| controller.toggle()),
            SizedBox::width(240.0).child(commands().controller(self.0.clone())),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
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
        Story {
            name: "A controller of the app's, expanded from outside",
            build: || stage::left(Steered),
        },
    ],
};
