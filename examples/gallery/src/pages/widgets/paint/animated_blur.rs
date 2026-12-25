use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedBlur);

/// A word that a tap blurs or clears.
#[derive(Clone, StatefulView)]
struct Spoiler;

struct Hidden(Signal<bool>);

impl StatefulView for Spoiler {
    type State = Hidden;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Hidden(ctx.signal(true))
    }
}

impl ViewState<Spoiler> for Hidden {
    fn build(&self, _view: &Spoiler, ctx: &dyn BuildContext) -> impl IntoView {
        let hidden = self.0;
        let sigma = if hidden.get(ctx) { 6.0 } else { 0.0 };
        let word = Padding::all(16.0).child(Text::new("The butler did it"));
        GestureDetector::new()
            .on_tap(move |ctx| hidden.update(ctx, |hidden| *hidden = !*hidden))
            .child(ClipRect::new().child(AnimatedBlur::new(sigma).child(word)))
    }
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
