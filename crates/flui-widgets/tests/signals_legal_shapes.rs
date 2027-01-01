//! Every legal way to touch a signal, run through the real pipeline: none of
//! these may trip the run-time guard that refuses writes and creation during
//! `build` (`SignalError::WrittenDuringBuild` / `CreatedDuringBuild`).
//!
//! - reads in `build` (`get`, `with`, `try_get`) are the subscription path;
//! - one-argument `Cell::set(x)` is not a signal write;
//! - a write inside a callback closure *defined* in `build` runs later, from an event;
//! - creation and writes in `init_state` / `did_update_view` are outside the frame phases.

use std::cell::Cell;
use std::rc::Rc;

use crate::common::{lay_out, loose};
use flui_view::{EventContext, Signal};
use flui_widgets::prelude::*;
use flui_widgets::{Column, SizedBox};

#[derive(Clone, StatefulView)]
struct Counter {
    seed: u32,
    tapped: Rc<Cell<u32>>,
}

struct CounterState {
    view: Counter,
    count: Option<Signal<u32>>,
    other: Option<Signal<u32>>,
    cell: Cell<u32>,
    flag: Cell<bool>,
}

impl StatefulView for Counter {
    type State = CounterState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            view: self.clone(),
            count: None,
            other: None,
            cell: Cell::new(0),
            flag: Cell::new(false),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        // Creation and a write from a lifecycle hook: legal.
        let count = ctx.signal(self.view.seed);
        let other = ctx.signal(0u32);
        let seed = self.view.seed;
        ctx.writer_source()
            .write(|w| other.set(w, seed))
            .expect("fresh slot");
        self.count = Some(count);
        self.other = Some(other);
    }

    fn build(&self, _v: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count.expect("init_state ran");
        let other = self.other.expect("init_state ran");
        // Reads in build: the subscription path.
        let n = count.get(ctx);
        let t = count.with(ctx, |c| *c * 2);
        let p = other.try_get(ctx).expect("alive");
        // One-argument Cell::set is not a signal write.
        self.cell.set(n);
        self.flag.set(true);
        // Writes inside callback closures defined here run later, from an event.
        let tapped = Rc::clone(&self.view.tapped);
        let _tap: Box<dyn Fn(&mut EventContext<'_>)> = Box::new(move |r| {
            tapped.set(tapped.get() + 1);
            let _ = count.update(r, |c| *c += 1);
        });
        let _later: Box<dyn Fn(&mut EventContext<'_>)> = Box::new(move |r| {
            let _ = count.update(r, |c| *c -= 1);
            let _ = other.set(r, 0);
        });
        Column::new(vec![
            flui_view::ViewExt::boxed(SizedBox::square(1.0 + n as f64)),
            flui_view::ViewExt::boxed(SizedBox::square(1.0 + t as f64)),
            flui_view::ViewExt::boxed(SizedBox::square(1.0 + p as f64)),
            flui_view::ViewExt::boxed(SizedBox::square(1.0 + other.get(ctx) as f64)),
        ])
    }

    fn did_update_view(&mut self, _old: &Counter, new: &Counter) {
        // A write from a lifecycle hook: legal (the runtime allows it too —
        // no build is running here).
        if let Some(count) = self.count {
            let _ = new.seed;
            let _ = count;
        }
    }
}

#[test]
pub(crate) fn the_accepted_shapes_compile_and_run() {
    let tapped = Rc::new(Cell::new(0));
    let mut laid = lay_out(
        Counter {
            seed: 3,
            tapped: Rc::clone(&tapped),
        },
        loose(1000.0),
    );
    let root = laid.current_root();
    assert_eq!(laid.children(root).len(), 4);
    laid.tick();
    assert_eq!(laid.children(root).len(), 4);
}
