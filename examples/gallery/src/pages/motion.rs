//! Stories that animate: a view that animates for as long as it is mounted, and a one-shot
//! effect, a transition or an animated change that plays at a press.
//!
//! Such a story starts still, so its page settles when it opens, and a button above it plays
//! it. The page test presses each `Run` and each `Play` button, sees the page animate, and
//! requires the page no longer animating: once `Stop` is pressed for a story that runs without
//! end, and 5 s after the press for a story played once.

use flui::prelude::*;

/// The label of the button over a stopped story.
pub const RUN: &str = "Run";
/// The label of the button over a running story.
pub const STOP: &str = "Stop";
/// The label of the button over a story that plays once at each press.
pub const PLAY: &str = "Play";

/// A story `build` draws stopped (`false`) or running (`true`), under the button that switches
/// between the two.
pub fn on_demand(build: fn(bool) -> BoxedView) -> BoxedView {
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

/// A story `build` draws from the number of presses of the `Play` button above it. What it
/// plays at a press ends on its own: an effect that repeats for as long as it is active is
/// an [`on_demand`] story.
pub fn on_press(build: fn(u64) -> BoxedView) -> BoxedView {
    OnPress { build }.boxed()
}

#[derive(Clone, StatefulView)]
struct OnPress {
    build: fn(u64) -> BoxedView,
}

struct Presses(Signal<u64>);

impl StatefulView for OnPress {
    type State = Presses;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Presses(ctx.signal(0))
    }
}

impl ViewState<OnPress> for Presses {
    fn build(&self, view: &OnPress, ctx: &dyn BuildContext) -> impl IntoView {
        let presses = self.0;
        // A `RawButton` has no ink of its own, so what animates after a press is the story.
        Column::new((
            Align::new(Alignment::CENTER_LEFT).child(
                RawButton::new(Text::new(PLAY))
                    .on_pressed(move |ctx| presses.update(ctx, |presses| *presses += 1)),
            ),
            SizedBox::height(8.0),
            (view.build)(presses.get(ctx)),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}
