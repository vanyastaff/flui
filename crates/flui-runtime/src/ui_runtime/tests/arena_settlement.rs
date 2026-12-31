//! A contest that a turn of the owner leaves to be settled is settled by the end of that turn:
//! nothing else comes back for it on a still screen.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use flui_foundation::ManualClock;
use flui_interaction::gesture::{GestureArena, GestureArenaMember, GestureContest};
use flui_view::Signal;

use super::*;

/// The contender that stays, which writes a signal once it wins.
struct Stays {
    writer: flui_view::WriterSource,
    won: Signal<bool>,
}

impl GestureArenaMember for Stays {
    fn accept_gesture(&self, _: GestureContest) {
        self.writer
            .write(|ctx| self.won.set(ctx, true))
            .expect("the slot is live");
    }

    fn reject_gesture(&self, _: GestureContest) {}
}

/// Leaves a contest with one contender, whose win waits for the next drain.
fn leave_a_contest(arena: &GestureArena, stays: &Rc<Stays>) {
    let pointer = flui_interaction::ids::PointerId::new(std::num::NonZeroU64::MIN);
    arena.add(pointer, stays);
    arena.close(pointer);
}

/// A root whose first build leaves a contest.
#[derive(Clone, StatelessView)]
struct LeavesAContest {
    arena: GestureArena,
    stays: Rc<OnceCell<Rc<Stays>>>,
    entered: Rc<Cell<bool>>,
    saw_the_win: Rc<Cell<bool>>,
}

impl StatelessView for LeavesAContest {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let stays = self.stays.get().expect("the test gives the contender");
        self.saw_the_win.set(stays.won.get(ctx));
        if !self.entered.replace(true) {
            leave_a_contest(&self.arena, stays);
        }
        SizedBox::new(10.0, 10.0)
    }
}

fn contender_of(ui_runtime: &UiRuntime, id: PresentationId) -> Rc<Stays> {
    ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(|owner| {
            Rc::new(Stays {
                writer: owner.writer_source(),
                won: owner.signal_graph().signal(false),
            })
        })
}

fn arena_of(ui_runtime: &UiRuntime, id: PresentationId) -> GestureArena {
    let presentation = ui_runtime
        .presentations
        .get(id)
        .expect("the window is open");
    presentation.gestures().arena().clone()
}

pub(crate) fn a_contest_a_build_leaves_is_settled_in_its_turn() {
    // The second window is asked as the first is.
    for secondary in [false, true] {
        let mut ui_runtime = UiRuntime::for_test();
        let first = ui_runtime.presentation_id();
        let second = ui_runtime.install_second_presentation_for_test();
        let id = if secondary { second } else { first };
        let view = LeavesAContest {
            arena: arena_of(&ui_runtime, id),
            stays: Rc::new(OnceCell::from(contender_of(&ui_runtime, id))),
            entered: Rc::default(),
            saw_the_win: Rc::default(),
        };
        ui_runtime
            .attach_root_widget_to_for_test(id, &view)
            .expect("the root attaches");
        let (mut clock, mut sink) = (ManualClock::new(), ScriptedSink::always_presents());
        assert!(ui_runtime.pump(&mut clock, &mut sink).presented());
        assert!(view.entered.get(), "the frame built the root");
        assert!(!view.saw_the_win.get());
        assert!(view.arena.is_empty(), "secondary: {secondary}");
        assert!(ui_runtime.has_pending_work(), "the write owes a frame");
        clock.advance(std::time::Duration::from_millis(16));
        // The rebuilt box looks the same, so the frame may show nothing.
        let _ = ui_runtime.pump(&mut clock, &mut sink);
        assert!(view.saw_the_win.get(), "the next frame shows it");
    }
}

/// A timer in the arena that leaves a contest when it comes due.
struct LeavesWhenDue {
    arena: GestureArena,
    stays: Rc<Stays>,
    fired: Cell<bool>,
}

impl GestureArenaMember for LeavesWhenDue {
    fn accept_gesture(&self, _: GestureContest) {}

    fn reject_gesture(&self, _: GestureContest) {}

    fn deadline(&self) -> Option<flui_platform::EventTime> {
        (!self.fired.get()).then(|| flui_platform::EventTime::from_nanos(0))
    }

    fn poll_deadline(&self, _: flui_platform::EventTime) {
        if !self.fired.replace(true) {
            leave_a_contest(&self.arena, &self.stays);
        }
    }
}

pub(crate) fn a_contest_left_outside_a_frame_is_settled_in_a_background_turn() {
    // It stands as the turn begins, or a deadline the turn serves leaves it.
    for from_a_deadline in [false, true] {
        let mut ui_runtime = UiRuntime::for_test();
        let id = ui_runtime.presentation_id();
        let arena = arena_of(&ui_runtime, id);
        let stays = contender_of(&ui_runtime, id);
        let due = Rc::new(LeavesWhenDue {
            arena: arena.clone(),
            stays: Rc::clone(&stays),
            fired: Cell::new(!from_a_deadline),
        });
        if from_a_deadline {
            let open = std::num::NonZeroU64::new(2).expect("not zero");
            arena.add(flui_interaction::ids::PointerId::new(open), &due);
        } else {
            leave_a_contest(&arena, &stays);
        }
        ui_runtime.pump_background();
        assert!(due.fired.get());
        let won = ui_runtime
            .presentation_widgets_for_test(id)
            .with_build_owner(|owner| stays.won.peek(owner.signal_graph(), |won| *won));
        assert_eq!(won, Ok(true), "from a deadline: {from_a_deadline}");
    }
}
