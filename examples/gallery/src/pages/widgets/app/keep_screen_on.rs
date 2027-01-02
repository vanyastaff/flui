use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(KeepScreenOn);

/// The subject as a film: a tap pauses it, and the line under it says what the screen does.
#[component]
fn Film(ctx: &dyn BuildContext, #[state(ctx.signal(true))] playing: Signal<bool>) -> impl IntoView {
    let is_playing = playing.get(ctx);
    let line = if is_playing {
        "Playing: the screen stays on"
    } else {
        "Paused: the screen turns off as you set it"
    };
    Column::new((
        KeepScreenOn::new(
            GestureDetector::new()
                .on_tap(move |ctx| playing.update(ctx, |on| *on = !*on))
                .child(stage::subject()),
        )
        .enabled(is_playing),
        Text::new(line),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .spacing(8.0)
}

pub(super) const PAGE: Page = Page {
    slug: "keep-screen-on",
    title: "KeepScreenOn",
    summary: "Keeps the display lit while its child is shown, though nobody touches the machine.",
    shows: SHOWS,
    stories: &[Story {
        name: "Tap to pause and let the screen go",
        build: || stage::left(Film),
    }],
};
