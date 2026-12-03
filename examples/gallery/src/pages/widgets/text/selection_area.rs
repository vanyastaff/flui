use flui::prelude::*;
use flui::widgets::{SelectionController, SelectionStyle};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SelectionArea);

/// The label of the button that selects every text of a story's area.
pub const SELECT_ALL: &str = "Select all";

/// An area `build` makes around the controller it is given, under a button that selects all
/// of it and a line that says what the area then holds selected.
#[derive(Clone, StatefulView)]
pub(in crate::pages::widgets) struct SelectingAll {
    pub(in crate::pages::widgets) build: fn(SelectionController) -> BoxedView,
}

pub(in crate::pages::widgets) struct Selected {
    controller: SelectionController,
    text: Signal<String>,
}

impl StatefulView for SelectingAll {
    type State = Selected;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Selected {
            controller: SelectionController::new(),
            text: ctx.signal(String::new()),
        }
    }
}

impl ViewState<SelectingAll> for Selected {
    fn build(&self, view: &SelectingAll, ctx: &dyn BuildContext) -> impl IntoView {
        let text = self.text;
        let controller = self.controller.clone();
        let shown = text.get(ctx);
        Column::new((
            FilledButton::new(Text::new(SELECT_ALL)).on_pressed(move |ctx| {
                let selected = controller
                    .select_all()
                    .ok()
                    .and_then(|()| controller.selected_text())
                    .map_or_default(|selected| selected.text.replace('\n', " / "));
                text.update(ctx, |shown| shown.clone_from(&selected))
            }),
            Text::new(format!("Holds selected: {shown}")),
            (view.build)(self.controller.clone()),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

/// Two texts, the paragraph the area selects across.
pub(in crate::pages::widgets) fn two_texts() -> BoxedView {
    Column::new((Text::new("First text"), Text::new("Second text")))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "selection-area",
    title: "SelectionArea",
    summary: "Lets a pointer, the keyboard or a screen reader select across the texts below it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Two texts selected as one",
            build: || {
                stage::left(SelectingAll {
                    build: |controller| {
                        SelectionArea::new(two_texts())
                            .controller(controller)
                            .boxed()
                    },
                })
            },
        },
        Story {
            name: "Highlight colors of its own",
            build: || {
                stage::left(SelectingAll {
                    build: |controller| {
                        SelectionArea::new(two_texts())
                            .controller(controller)
                            .style(SelectionStyle::new(swatch::SUBJECT, swatch::OTHER))
                            .boxed()
                    },
                })
            },
        },
        Story {
            name: "No magnifier over a drag",
            build: || stage::left(SelectionArea::new(two_texts()).no_magnifier()),
        },
    ],
};
