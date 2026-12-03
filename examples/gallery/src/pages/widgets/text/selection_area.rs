use flui::prelude::*;
use flui::semantics::SemanticsRole;
use flui::widgets::{DotHandles, PlainMagnifier, SelectionController, SelectionStyle};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SelectionArea);

/// A setting of an area as code writes it.
pub(in crate::pages::widgets) type Configured = fn(SelectionArea) -> SelectionArea;

/// An area over `content`, set up by `configure`, under a button that selects all of it and a
/// line that says what the area's `on_selection_changed` heard.
#[derive(Clone, StatefulView)]
pub(in crate::pages::widgets) struct SelectingAll {
    pub(in crate::pages::widgets) content: fn() -> BoxedView,
    pub(in crate::pages::widgets) configure: Configured,
}

pub(in crate::pages::widgets) struct Selected {
    controller: SelectionController,
    heard: Signal<String>,
}

impl StatefulView for SelectingAll {
    type State = Selected;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Selected {
            controller: SelectionController::new(),
            heard: ctx.signal(String::new()),
        }
    }
}

impl ViewState<SelectingAll> for Selected {
    fn build(&self, view: &SelectingAll, ctx: &dyn BuildContext) -> impl IntoView {
        let heard = self.heard;
        let controller = self.controller.clone();
        let area = SelectionArea::new((view.content)())
            .controller(self.controller.clone())
            .on_selection_changed(move |ctx, change| {
                let text = change
                    .selected
                    .as_ref()
                    .map_or_default(|selected| selected.text.replace('\n', " / "));
                heard.update(ctx, |line| line.clone_from(&text))
            });
        Column::new((
            FilledButton::new(Text::new("Select all")).on_pressed(move |_| {
                controller.select_all().expect(
                    "BUG: the area under the button is mounted, and a press is not a build",
                );
            }),
            Text::new(format!("on_selection_changed heard: {}", heard.get(ctx))),
            (view.configure)(area),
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

/// One setting each.
const SETTINGS: [(&str, Configured); 6] = [
    ("defaults", |area| area),
    (".style(..)", |area| {
        area.style(SelectionStyle::new(swatch::SUBJECT, swatch::OTHER))
    }),
    (".handles(DotHandles::new(..))", |area| {
        area.handles(DotHandles::new(swatch::SUBJECT))
    }),
    (".magnifier(PlainMagnifier::capsule())", |area| {
        area.magnifier(PlainMagnifier::capsule())
    }),
    (".no_magnifier()", SelectionArea::no_magnifier),
    (".semantics_role(SemanticsRole::Document)", |area| {
        area.semantics_role(SemanticsRole::Document)
    }),
];

pub(super) const PAGE: Page = Page {
    slug: "selection-area",
    title: "SelectionArea",
    summary: "Lets a pointer, the keyboard or a screen reader select across the texts below it.",
    shows: SHOWS,
    stories: &[Story {
        name: "Two texts selected as one, with one setting each",
        build: || {
            stage::cases(320.0, &SETTINGS, |configure| {
                SelectingAll {
                    content: two_texts,
                    configure,
                }
                .boxed()
            })
        },
    }],
};
