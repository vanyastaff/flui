//! A widget the tree animates without end, for the tests of what a running ticker holds. The kit's
//! repeating indicators are moved by the raster side, which leaves a window at rest.

use std::time::Duration;

use flui_animation::{AnimationController, DrivenController, RepeatMode};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_widgets::SizedBox;

/// Repeats an animation of its own from its mount on.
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
            .rebind(VsyncScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let _run = self.0.controller().repeat(RepeatMode::Restart);
    }

    fn build(&self, _view: &Ticking, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(20.0, 20.0)
    }

    fn dispose(&mut self) {
        self.0.dispose();
    }
}
