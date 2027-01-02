use flui::prelude::*;
use flui::widgets::{RawButton, ScreenOrientation};

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(HoldOrientation);

/// The subject on a phone's screen: each tap asks for the next way up.
#[component]
fn Turning(ctx: &dyn BuildContext, #[state(ctx.signal(0))] asked: Signal<usize>) -> impl IntoView {
    let (orientation, line) = ASKED[asked.get(ctx) % ASKED.len()];
    Column::new((
        HoldOrientation::new(
            orientation,
            RawButton::new(Semantics::new().label("Turn").child(stage::subject()))
                .on_pressed(move |ctx| asked.update(ctx, |at| *at = (*at + 1) % ASKED.len())),
        ),
        Text::new(line),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .spacing(8.0)
}

const ASKED: [(Option<ScreenOrientation>, &str); 4] = [
    (None, "The screen turns with the phone"),
    (Some(ScreenOrientation::Landscape), "On its side"),
    (Some(ScreenOrientation::Portrait), "Upright"),
    (Some(ScreenOrientation::Current), "As it is now"),
];

pub(super) const PAGE: Page = Page {
    slug: "hold-orientation",
    title: "HoldOrientation",
    summary: "Holds a phone's screen upright, on its side or as it is while its child is shown.",
    shows: SHOWS,
    stories: &[Story {
        name: "Tap to ask for the next way up",
        build: || stage::left(Turning),
    }],
};
