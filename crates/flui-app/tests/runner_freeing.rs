//! What a window removes is destroyed in portions the loop hands out between
//! its frames (ADR-0541 §3): on a whole application on the headless platform,
//! with a budget of one value.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_app::testing::HeadlessRun;
use flui_app::{AppConfig, Application, ExitPolicy};
use flui_foundation::{ManualClock, MonotonicClock};
use flui_runtime::ui_runtime::FreeBudget;
use flui_view::prelude::*;
use flui_widgets::{Column, SizedBox};

/// Counts itself in the cell when it is destroyed.
struct Counted(Rc<Cell<usize>>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[derive(Clone, StatelessView)]
struct Row {
    _counted: Rc<Counted>,
}

impl StatelessView for Row {
    fn build(&self, _: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

#[derive(Clone, StatefulView)]
struct Root {
    rows: Rc<RefCell<Vec<BoxedView>>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct RootState;

impl StatefulView for Root {
    type State = RootState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RootState {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        RootState
    }
}

impl ViewState<Root> for RootState {
    fn build(&self, view: &Root, _: &dyn BuildContext) -> impl IntoView {
        Column::new(view.rows.borrow().clone())
    }
}

/// A frame takes four rows away, and turns without a frame destroy them one
/// value at a time, each asked for as a deadline of the loop, which hears its
/// input first. The last of them asks for none.
///
/// Red-check: answer the time of the question as the deadline, and it moves.
/// ```diff
/// src/app/runtime.rs
/// -        let freeing = self.freeing_turn.next();
/// +        let freeing = self.freeing_turn.next();
/// +        let freeing = freeing.map(|_| flui_foundation::MonotonicClock::now(&self.clock));
/// ```
/// Red-check: leave the freeing out of the turn deadline.
/// ```diff
/// src/app/runtime.rs
/// -            .chain([clipboard, raster_turn, way_back, background, freeing])
/// +            .chain([clipboard, raster_turn, way_back, background])
/// ```
/// Red-check: leave the freeing out of the owner's turn, and the count stands still.
/// ```diff
/// src/app/runner/host.rs
/// -                commands.contain(super::owner_dispatch::serve_freeing);
/// ```
pub(crate) fn what_left_a_window_is_freed_between_its_frames() {
    let destroyed = Rc::new(Cell::new(0));
    let row = || {
        let counted = Counted(Rc::clone(&destroyed));
        Row {
            _counted: Rc::new(counted),
        }
        .boxed()
    };
    let root = Root {
        rows: Rc::new(RefCell::new((0..4).map(|_| row()).collect())),
        rebuild: Rc::default(),
    };
    let (rows, rebuild) = (Rc::clone(&root.rows), Rc::clone(&root.rebuild));

    let application =
        Application::new().config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed));
    let clock = ManualClock::new();
    let one = FreeBudget::Values(std::num::NonZeroUsize::MIN);
    let run = HeadlessRun::start_freeing(application, root, clock.clone(), one);
    run.run_owner_turn();
    let window = run.open_windows().pop().expect("the main window opened");
    let renderer = run.renderer(&window).expect("the window renders");

    let turn = || {
        clock.advance(Duration::from_millis(1));
        run.run_owner_turn_at(clock.now());
    };
    for _ in 0..60 {
        turn();
    }
    assert_eq!(destroyed.get(), 0);

    rows.borrow_mut().clear();
    let handle = rebuild.borrow().clone().expect("the root mounted");
    handle.schedule(RebuildReason::StateChange);
    run.run_owner_turn();
    let drawn = renderer.frames_presented();
    assert!(destroyed.get() < 4, "the frame does not wait for them");

    let mut turns = 0;
    while destroyed.get() < 4 {
        let asked = run.turn_deadline();
        assert!(asked.is_some(), "{} so far", destroyed.get());
        clock.advance(Duration::from_millis(1));
        assert_eq!(
            run.turn_deadline(),
            asked,
            "it stands still for a loop to reach"
        );
        let before = destroyed.get();
        turn();
        assert!(destroyed.get() - before <= 1, "one value a turn");
        turns += 1;
        assert!(turns < 40, "{} after {turns} turns", destroyed.get());
    }
    assert!(turns >= 3);
    for _ in 0..20 {
        turn();
    }
    assert_eq!(renderer.frames_presented(), drawn, "no frame for it");
    assert!(
        run.turn_deadline().is_none_or(|at| at > clock.now()),
        "and no turn at once"
    );
}
