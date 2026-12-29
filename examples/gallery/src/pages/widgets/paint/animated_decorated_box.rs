use std::time::Duration;

use flui::geometry::Offset;
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
    Gradient, LinearGradient,
};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedDecoratedBox);

/// A plain card, or one lifted off the page in the colors of a sunset.
fn look(lifted: bool) -> BoxDecoration {
    let (lift, corner) = if lifted { (18.0, 28.0) } else { (2.0, 12.0) };
    let edge = if lifted {
        Color::rgba(255, 255, 255, 120)
    } else {
        Color::rgb(196, 200, 212)
    };
    let shadow = BoxShadow::new(
        Color::rgba(40, 20, 80, 90),
        Offset::new(0.0, lift),
        lift * 1.6,
        0.0,
    );
    // A gradient lying down too: decorations with the same parts keep their speed when turned midway.
    let sunset = if lifted {
        [
            Color::rgb(255, 190, 110),
            Color::rgb(240, 96, 140),
            Color::rgb(90, 50, 170),
        ]
    } else {
        [Color::rgb(244, 245, 250); 3]
    };
    let fill = BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::diagonal(sunset)));
    fill.set_border(Some(Border::all(BorderSide::new(
        edge,
        1.0,
        BorderStyle::Solid,
    ))))
    .set_border_radius(Some(BorderRadius::circular(corner)))
    .set_box_shadow(Some(vec![shadow]))
}

/// A card that a tap lifts and puts down.
#[derive(Clone, StatefulView)]
struct Card;

struct Lifted(Signal<bool>);

impl StatefulView for Card {
    type State = Lifted;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Lifted(ctx.signal(false))
    }
}

impl ViewState<Card> for Lifted {
    fn build(&self, _view: &Card, ctx: &dyn BuildContext) -> impl IntoView {
        let lifted = self.0;
        let card = AnimatedDecoratedBox::new(look(lifted.get(ctx)))
            .duration(Duration::from_millis(450))
            .child(SizedBox::new(240.0, 144.0));
        let button = RawButton::new(Semantics::new().label("Lift the card").child(card))
            .on_pressed(move |ctx| lifted.update(ctx, |lifted| *lifted = !*lifted));
        Padding::all(32.0).child(button)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-decorated-box",
    title: "AnimatedDecoratedBox",
    summary: "Decorates its box, and moves to a new decoration through a transition: fill, border, \
              corners and shadows at once.",
    shows: SHOWS,
    stories: &[Story {
        name: "A tap lifts the card; another on the way puts it down at the speed it has",
        build: || stage::left(Card),
    }],
};
