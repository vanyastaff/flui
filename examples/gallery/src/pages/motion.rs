//! Stories of a view that animates for as long as it is mounted.
//!
//! Such a story starts stopped, so its page settles when it opens, and a button above it starts
//! and stops the animation: the page test presses it, sees the page animate, stops it and
//! requires the page settled again.

use flui::prelude::*;

/// The label of the button over a stopped story.
pub const RUN: &str = "Run";
/// The label of the button over a running story.
pub const STOP: &str = "Stop";

/// A story `build` draws stopped (`false`) or running (`true`), under the button that switches
/// between the two.
pub(crate) fn on_demand(build: fn(bool) -> BoxedView) -> BoxedView {
    OnDemand { build }.boxed()
}

#[derive(Clone, StatefulView)]
struct OnDemand {
    build: fn(bool) -> BoxedView,
}

struct OnDemandState {
    running: Signal<bool>,
}

impl StatefulView for OnDemand {
    type State = OnDemandState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OnDemandState {
            running: ctx.signal(false),
        }
    }
}

impl ViewState<OnDemand> for OnDemandState {
    fn build(&self, view: &OnDemand, ctx: &dyn BuildContext) -> impl IntoView {
        let running = self.running;
        let on = running.get(ctx);
        Column::new((
            Align::new(Alignment::CENTER_LEFT).child(
                RawButton::new(Text::new(if on { STOP } else { RUN }))
                    .on_pressed(move |ctx| running.update(ctx, |on| *on = !*on)),
            ),
            SizedBox::height(8.0),
            (view.build)(on),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}
