use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedBackdropBlur);

/// `child` on a pane of glass over a word.
fn over_a_word(sigma: f64, child: impl IntoView) -> BoxedView {
    let word = Padding::all(16.0).child(Text::new("The butler did it"));
    let pane = AnimatedBackdropBlur::new(sigma).child(child);
    Stack::new((word, Positioned::fill(pane))).boxed()
}

/// A pane over a word that a tap frosts or clears.
#[derive(Clone, StatefulView)]
struct Pane;

struct Frosted(Signal<bool>);

impl StatefulView for Pane {
    type State = Frosted;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Frosted(ctx.signal(true))
    }
}

impl ViewState<Pane> for Frosted {
    fn build(&self, _view: &Pane, ctx: &dyn BuildContext) -> impl IntoView {
        let frosted = self.0;
        let sigma = if frosted.get(ctx) { 6.0 } else { 0.0 };
        GestureDetector::new()
            .on_tap(move |ctx| frosted.update(ctx, |frosted| *frosted = !*frosted))
            .child(over_a_word(sigma, SizedBox::expand()))
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-backdrop-blur",
    title: "AnimatedBackdropBlur",
    summary: "Blurs what is behind its child, and moves to a new blur through a transition.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A tap clears the pane, and another frosts it",
            build: || stage::left(Pane),
        },
        Story {
            name: "At rest at three deviations",
            build: || {
                stage::cases(
                    264.0,
                    &[("0.0", 0.0), ("2.0", 2.0), ("6.0", 6.0)],
                    |sigma| stage::left(over_a_word(sigma, SizedBox::expand())),
                )
            },
        },
    ],
};
