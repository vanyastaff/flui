//! A widget the tree animates without end, for the tests of what a running ticker holds. The kit's
//! repeating indicators are moved by the raster side, which leaves a window at rest.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation, AnimationController, DrivenController, RepeatMode};
use flui_painting::styling::Color;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::*;
use flui_widgets::{ColoredBox, FadeTransition, SizedBox};

/// A box that fades in again and again from its mount on.
#[derive(Debug, Clone, StatefulView)]
pub(crate) struct Ticking;

pub(crate) struct TickingState(DrivenController);

impl StatefulView for Ticking {
    type State = TickingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        TickingState(AnimationController::builder(Duration::from_millis(300)).build_on(None))
    }
}

impl ViewState<Ticking> for TickingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.0
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let _run = self.0.controller().repeat(RepeatMode::Restart);
    }

    fn build(&self, _view: &Ticking, _ctx: &dyn BuildContext) -> impl IntoView {
        let opacity: Rc<dyn Animation<f64>> = Rc::new(self.0.controller().clone());
        FadeTransition::new(opacity)
            .child(ColoredBox::new(Color::RED).child(SizedBox::new(20.0, 20.0)))
    }

    fn dispose(&mut self) {
        self.0.dispose();
    }
}
