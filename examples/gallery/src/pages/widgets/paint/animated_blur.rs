use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedBlur);

/// A word that a tap blurs or clears.
#[component]
fn Spoiler(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(true))] hidden: Signal<bool>,
) -> impl IntoView {
    let sigma = if hidden.get(ctx) { 6.0 } else { 0.0 };
    let word = Padding::all(16.0).child(Text::new("The butler did it"));
    RawButton::new(ClipRect::new().child(AnimatedBlur::new(sigma).child(word)))
        .on_pressed(move |ctx| hidden.update(ctx, |hidden| *hidden = !*hidden))
}

pub(super) const PAGE: Page = Page {
    slug: "animated-blur",
    title: "AnimatedBlur",
    summary: "Blurs its child, and moves to a new blur through a transition.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A tap clears the word, and another blurs it",
            build: || stage::left(Spoiler),
        },
        Story {
            name: "At rest at three deviations",
            build: || {
                stage::cases(
                    264.0,
                    &[("0.0", 0.0), ("2.0", 2.0), ("6.0", 6.0)],
                    |sigma| {
                        let subject = Padding::all(16.0).child(stage::subject());
                        stage::left(ClipRect::new().child(AnimatedBlur::new(sigma).child(subject)))
                    },
                )
            },
        },
    ],
};
