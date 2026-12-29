use flui::material::{ElevatedButton, Switch};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(PressFeedbackMode);

/// A button that on a phone clicks, and one switch that silences it.
#[derive(Clone, StatefulView)]
struct Button;

struct Answers(Signal<bool>);

impl StatefulView for Button {
    type State = Answers;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Answers(ctx.signal(true))
    }
}

impl ViewState<Button> for Answers {
    fn build(&self, _view: &Button, ctx: &dyn BuildContext) -> impl IntoView {
        let answers = self.0;
        let enabled = answers.get(ctx);
        Column::new((
            PressFeedbackMode::new(ElevatedButton::new(Text::new("Press")).on_pressed(|_ctx| {}))
                .enabled(enabled),
            Semantics::new()
                .label("Press feedback")
                .child(Switch::new(enabled).on_changed(move |ctx, on| answers.set(ctx, on))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "press-feedback-mode",
    title: "PressFeedbackMode",
    summary: "Switches off the click and the vibration that the controls inside it answer a press with on a phone.",
    shows: SHOWS,
    stories: &[Story {
        name: "Press the button with the switch on and off",
        build: || stage::left(Button),
    }],
};
