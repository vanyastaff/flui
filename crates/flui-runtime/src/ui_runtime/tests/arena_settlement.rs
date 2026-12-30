//! A contest that a build leaves to be settled is settled by the end of that frame: nothing else
//! comes back for it on a still screen.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use flui_interaction::gesture::{GestureArenaMember, GestureContest};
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

/// A root whose first build with a contest leaves it to its one contender.
#[derive(Clone, StatelessView)]
struct LeavesAContest {
    arena: flui_interaction::gesture::GestureArena,
    stays: Rc<OnceCell<Rc<Stays>>>,
    entered: Rc<Cell<bool>>,
    saw_the_win: Rc<Cell<bool>>,
}

impl StatelessView for LeavesAContest {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        if let Some(stays) = self.stays.get() {
            self.saw_the_win.set(stays.won.get(ctx));
            if !self.entered.replace(true) {
                let pointer = flui_interaction::ids::PointerId::new(std::num::NonZeroU64::MIN);
                self.arena.add(pointer, stays);
                self.arena.close(pointer);
            }
        }
        SizedBox::new(10.0, 10.0)
    }
}

pub(crate) fn a_contest_a_build_leaves_is_settled_in_its_frame() {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let graph = ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(|owner| owner.signal_graph().clone());
    let won = graph.signal(false);
    let view = LeavesAContest {
        arena: ui_runtime.gestures().arena().clone(),
        stays: Rc::new(OnceCell::from(Rc::new(Stays {
            writer: ui_runtime
                .presentation_widgets_for_test(id)
                .with_build_owner(flui_view::__runtime::BuildOwner::writer_source),
            won,
        }))),
        entered: Rc::default(),
        saw_the_win: Rc::default(),
    };
    ui_runtime
        .attach_root_widget(&view)
        .expect("the root attaches");
    let mut backend = ScriptedSink::always_presents();
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut backend));
    assert!(view.entered.get(), "the frame built the root");
    assert_eq!(won.peek(&graph, |won| *won), Ok(true), "the frame settled");
    assert!(ui_runtime.has_pending_work(), "the write asks for a frame");
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut backend));
    assert!(view.saw_the_win.get(), "the next frame shows it");
}
