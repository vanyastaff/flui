use flui::geometry::{Corners, EdgeInsets};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedClip, AnimatedClipRRect, AnimatedClipRSuperellipse);

/// A swatch that a tap turns from a circle to a square and back.
#[derive(Clone, StatefulView)]
struct Avatar;

struct Round(Signal<bool>);

impl StatefulView for Avatar {
    type State = Round;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Round(ctx.signal(true))
    }
}

impl ViewState<Avatar> for Round {
    fn build(&self, _view: &Avatar, ctx: &dyn BuildContext) -> impl IntoView {
        let round = self.0;
        let radius = if round.get(ctx) { 40.0 } else { 4.0 };
        let face = ColoredBox::new(Color::rgb(45, 125, 210)).child(SizedBox::new(80.0, 80.0));
        let clip: AnimatedClipRRect = AnimatedClip::new(radius);
        GestureDetector::new()
            .on_tap(move |ctx| round.update(ctx, |round| *round = !*round))
            .child(clip.child(face))
    }
}

/// A row that a tap opens into the whole of its card, and another closes.
#[derive(Clone, StatefulView)]
struct Row;

struct Open(Signal<bool>);

impl StatefulView for Row {
    type State = Open;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Open(ctx.signal(false))
    }
}

impl ViewState<Row> for Open {
    fn build(&self, _view: &Row, ctx: &dyn BuildContext) -> impl IntoView {
        let open = self.0;
        let (hidden, below) = if open.get(ctx) {
            (0.0, 24.0)
        } else {
            (112.0, 8.0)
        };
        let clip = AnimatedClipRRect::new(8.0)
            .radii(Corners::new(8.0, 8.0, below, below))
            .inset(EdgeInsets::new(0.0, 0.0, hidden, 0.0))
            .child(stage::tile(Color::rgb(45, 125, 210), 240.0, 160.0));
        GestureDetector::new()
            .on_tap(move |ctx| open.update(ctx, |open| *open = !*open))
            .child(clip)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-clip",
    title: "AnimatedClip",
    summary: "Cuts its child to a shape in its box, and moves to a new one through a transition.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A tap turns the circle into a square, and another back",
            build: || stage::left(Avatar),
        },
        Story {
            name: "A tap opens the row into its card, and another closes it",
            build: || stage::left(Row),
        },
        Story {
            name: "At rest at three radii, with corners that are arcs",
            build: || {
                stage::cases(
                    264.0,
                    &[("0.0", 0.0), ("12.0", 12.0), ("40.0", 40.0)],
                    |radius| stage::left(AnimatedClipRRect::new(radius).child(stage::subject())),
                )
            },
        },
        Story {
            name: "The same radii, with corners that blend into the edges",
            build: || {
                stage::cases(
                    264.0,
                    &[("0.0", 0.0), ("12.0", 12.0), ("40.0", 40.0)],
                    |radius| {
                        let subject = stage::subject();
                        stage::left(AnimatedClipRSuperellipse::new(radius).child(subject))
                    },
                )
            },
        },
    ],
};
