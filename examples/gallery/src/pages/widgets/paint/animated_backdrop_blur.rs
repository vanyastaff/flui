use flui::painting::paint::{GlassLens, UnitAmount};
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
#[component]
fn Pane(ctx: &dyn BuildContext, #[state(ctx.signal(true))] frosted: Signal<bool>) -> impl IntoView {
    let sigma = if frosted.get(ctx) { 6.0 } else { 0.0 };
    RawButton::new(over_a_word(sigma, SizedBox::expand()))
        .on_pressed(move |ctx| frosted.update(ctx, |frosted| *frosted = !*frosted))
}

/// A piece of glass over a word that a tap presses flat and lets go.
#[component]
fn Lens(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(false))] pressed: Signal<bool>,
) -> impl IntoView {
    let lens = if pressed.get(ctx) {
        GlassLens::new(8.0).dispersion(UnitAmount::ZERO)
    } else {
        GlassLens::new(f64::INFINITY).dispersion(UnitAmount::new(0.4))
    };
    let word = Padding::all(16.0).child(Text::new("The butler did it"));
    let pane = AnimatedBackdropBlur::new(1.0)
        .lens(lens)
        .child(SizedBox::expand());
    RawButton::new(Stack::new((word, Positioned::fill(pane))))
        .on_pressed(move |ctx| pressed.update(ctx, |pressed| *pressed = !*pressed))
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
            name: "A tap presses the glass flat, and another lets it go",
            build: || stage::left(Lens),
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
