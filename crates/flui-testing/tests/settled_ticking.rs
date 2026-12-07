//! What a held frame reads of its tickers: a running animation controller ticks, and the same
//! controller, stopped while it stays registered with the window, does not, even while other
//! work keeps the window busy.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{AnimationController, DrivenController, RepeatMode};
use flui_testing::scenario::Tester;
use flui_testing::widgets::SharedSignal;
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_widgets::Text;

/// Repeats one animation of 300 ms from its mount, its controller kept for the test, and shows
/// the number the test sets.
#[derive(Clone, StatefulView)]
struct Repeating {
    kept: Rc<RefCell<Option<AnimationController>>>,
    number: SharedSignal<u32>,
}

struct RepeatingState {
    controller: DrivenController,
    kept: Rc<RefCell<Option<AnimationController>>>,
    number: SharedSignal<u32>,
}

impl StatefulView for Repeating {
    type State = RepeatingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RepeatingState {
            controller: AnimationController::builder(Duration::from_millis(300)).build_on(None),
            kept: Rc::clone(&self.kept),
            number: self.number.clone(),
        }
    }
}

impl ViewState<Repeating> for RepeatingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.number.bind(ctx);
        self.controller
            .rebind(VsyncScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let controller = self.controller.controller();
        *self.kept.borrow_mut() = Some(controller.clone());
        let _ = controller.repeat(RepeatMode::Restart);
    }

    fn build(&self, _view: &Repeating, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.number.get(ctx).to_string())
    }
}

/// `Settled::is_ticking` reads the ticker among the causes held: true while the controller runs;
/// false once it is stopped, though it stays registered with the window, and while a rebuild
/// the test asked for keeps the window busy.
///
/// Fails if the read misses the ticker's cause, or counts a cause of another reason.
#[test]
fn a_held_frame_ticks_while_its_controller_runs_and_not_once_it_stops() {
    let kept = Rc::new(RefCell::new(None));
    let number = SharedSignal::new(0);
    let mut t = Tester::mount(Repeating {
        kept: Rc::clone(&kept),
        number: number.clone(),
    });
    t.pump();
    assert!(
        t.freeze_at(Duration::ZERO).is_ticking(),
        "a running controller keeps a ticker running"
    );
    kept.borrow()
        .as_ref()
        .expect("the state kept its controller")
        .stop()
        .expect("a mounted controller stops");
    t.pump();
    number.set(1);
    {
        let held = t.freeze_at(Duration::ZERO);
        assert!(
            !held.running().is_empty(),
            "the rebuild the test asked for keeps the window busy"
        );
        assert!(!held.is_ticking(), "a stopped controller names no ticker");
    }
    t.pump();
    t.finish();
}
