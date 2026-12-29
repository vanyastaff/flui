use std::time::Duration;

use flui::geometry::Point;
use flui::painting::styling::MeshGradient;
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(AnimatedMeshGradient);

const DUSK: Color = Color::rgb(58, 28, 130);
const ROSE: Color = Color::rgb(240, 96, 140);
const SAND: Color = Color::rgb(255, 214, 150);
const SKY: Color = Color::rgb(84, 176, 250);

/// Three rows of three colors, from the sky down or from the ground up.
fn sky(evening: bool) -> MeshGradient {
    let mut rows = [SKY, SAND, SKY, SAND, ROSE, SAND, DUSK, ROSE, DUSK];
    let mut middle = Point::new(0.35, 0.3);
    if evening {
        rows.reverse();
        middle = Point::new(0.65, 0.7);
    }
    MeshGradient::try_even(3, rows)
        .expect("three rows of three colors")
        .with_point_at(1, 1, middle)
}

/// A sky that a tap turns to evening and back.
#[derive(Clone, StatefulView)]
struct Sky;

struct Evening(Signal<bool>);

impl StatefulView for Sky {
    type State = Evening;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Evening(ctx.signal(false))
    }
}

impl ViewState<Sky> for Evening {
    fn build(&self, _view: &Sky, ctx: &dyn BuildContext) -> impl IntoView {
        let evening = self.0;
        let sky = AnimatedMeshGradient::new(sky(evening.get(ctx)))
            .duration(Duration::from_millis(900))
            .child(SizedBox::new(264.0, 176.0));
        RawButton::new(Semantics::new().label("Turn the sky").child(sky))
            .on_pressed(move |ctx| evening.update(ctx, |evening| *evening = !*evening))
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-mesh-gradient",
    title: "AnimatedMeshGradient",
    summary: "Fills its box with a gradient over a grid of points, and moves to a new one through a \
              transition.",
    shows: SHOWS,
    stories: &[Story {
        name: "A tap turns the sky to evening; another on the way sends it back at the speed it has",
        build: || stage::left(Sky),
    }],
};
