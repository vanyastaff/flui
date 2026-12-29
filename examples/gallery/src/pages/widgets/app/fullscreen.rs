use flui::prelude::*;
use flui::widgets::RawButton;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Fullscreen);

/// The subject as a film: a tap makes it large and small again, and leaving fullscreen by the
/// system's own way makes it small too.
#[derive(Clone, StatefulView)]
struct Film;

struct Large(Signal<bool>);

impl StatefulView for Film {
    type State = Large;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Large(ctx.signal(false))
    }
}

impl ViewState<Film> for Large {
    fn build(&self, _view: &Film, ctx: &dyn BuildContext) -> impl IntoView {
        let large = self.0;
        let is_large = large.get(ctx);
        let line = if is_large {
            "Fullscreen: tap to leave"
        } else {
            "In its window: tap to fill the screen"
        };
        Column::new((
            Fullscreen::new(
                RawButton::new(
                    Semantics::new()
                        .label("Fill the screen")
                        .child(stage::subject()),
                )
                .on_pressed(move |ctx| large.update(ctx, |on| *on = !*on)),
            )
            .enabled(is_large)
            .on_leave(move |ctx| large.set(ctx, false)),
            Text::new(line),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "fullscreen",
    title: "Fullscreen",
    summary: "Has the window fullscreen while its child is shown: on a phone without the system bars.",
    shows: SHOWS,
    stories: &[Story {
        name: "Tap to fill the screen",
        build: || stage::left(Film),
    }],
};
