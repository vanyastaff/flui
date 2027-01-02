//! [`SharedSignal`]: a value a test and the view that reads it both hold.
//!
//! A test builds its views around a model it also drives from outside:
//! the test sets an input, pumps, and asserts what the view rebuilt from. The
//! model is a `Signal` (ADR-0074); a signal belongs to an element's graph, so
//! the reading view's `create_state` creates it with [`SharedSignal::bind`],
//! the state is born holding the `Signal`, and the test reaches it through
//! the writer source the view took there.
//!
//! ```rust,ignore
//! let shown = SharedSignal::new(true);
//! // in the view and its state:
//! //   create_state(&self, ctx)  { ShownState { shown: self.shown.bind(ctx) } }
//! //   build(&self, _, ctx)      { if self.shown.get(ctx) { .. } }
//! let mut t = Tester::mount(view(shown.clone()));
//! shown.set(false);
//! t.pump();
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use flui_view::LifecycleContext;
use flui_view::prelude::*;

struct BoundSignal<T: 'static> {
    signal: Signal<T>,
    writer: WriterSource,
}

struct Shared<T: 'static> {
    /// What `bind` seeds a signal with when no live signal holds the value:
    /// the first value, then the one the test last wrote.
    initial: RefCell<T>,
    bound_signal: RefCell<Option<BoundSignal<T>>>,
}

/// A test-owned value held in a signal its reading view creates.
pub struct SharedSignal<T: 'static> {
    shared: Rc<Shared<T>>,
}

impl<T: 'static> Clone for SharedSignal<T> {
    fn clone(&self) -> Self {
        Self {
            shared: Rc::clone(&self.shared),
        }
    }
}

impl<T: std::fmt::Debug + 'static> std::fmt::Debug for SharedSignal<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedSignal")
            .field("bound", &self.shared.bound_signal.borrow().is_some())
            .finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> SharedSignal<T> {
    /// A value that seeds the signal the first reading view creates.
    #[must_use]
    pub fn new(initial: T) -> Self {
        Self {
            shared: Rc::new(Shared {
                initial: RefCell::new(initial),
                bound_signal: RefCell::new(None),
            }),
        }
    }

    /// Create the signal in the calling element's graph and hand it to the
    /// state. Call from `create_state`, so the state is born holding it.
    ///
    /// A handle has one reading view at a time. A later `bind`, as on a
    /// remount, creates a new signal seeded with the value the test last
    /// wrote (a value an event callback wrote into the earlier signal is not
    /// carried over); from then on the test's writes reach the new signal
    /// alone.
    #[must_use = "the state holds the signal it reads"]
    pub fn bind(&self, ctx: &dyn LifecycleContext) -> Signal<T> {
        let signal = ctx.signal(self.shared.initial.borrow().clone());
        *self.shared.bound_signal.borrow_mut() = Some(BoundSignal {
            signal,
            writer: ctx.writer_source(),
        });
        signal
    }

    /// Read outside any frame, without depending on the value.
    pub fn peek<R>(&self, mut f: impl FnMut(&T) -> R) -> R {
        let bound_signal = self.shared.bound_signal.borrow();
        match bound_signal.as_ref() {
            Some(bound_signal) => bound_signal
                .writer
                .write(|ctx| bound_signal.signal.peek(ctx, &mut f))
                .expect("the bound signal is alive while its view is mounted"),
            None => f(&self.shared.initial.borrow()),
        }
    }

    /// The value, read outside any frame.
    #[must_use]
    pub fn value(&self) -> T {
        self.peek(T::clone)
    }

    /// Update the value: before `bind`, this changes the seed; after `bind`, it writes the signal,
    /// schedules the readers, and keeps the value as the seed of a later `bind`.
    pub fn update<R>(&self, mut f: impl FnMut(&mut T) -> R) -> R {
        let bound_signal = self.shared.bound_signal.borrow();
        match bound_signal.as_ref() {
            Some(bound_signal) => {
                let out = bound_signal
                    .writer
                    .write(|ctx| bound_signal.signal.update(ctx, &mut f))
                    .expect("the bound signal is alive while its view is mounted");
                self.keep_seed(bound_signal);
                out
            }
            None => f(&mut self.shared.initial.borrow_mut()),
        }
    }

    /// [`update`](Self::update) with a new value.
    pub fn set(&self, value: T) {
        let mut value = Some(value);
        self.update(|current| {
            *current = value.take().expect("BUG: the closure runs once");
        });
    }

    /// [`set`](Self::set) that compares first: an equal value marks no reader, as
    /// [`flui_view::SignalWriteExt::set_if_changed`] does. Returns whether it wrote.
    pub fn set_if_changed(&self, value: T) -> bool
    where
        T: PartialEq,
    {
        let bound_signal = self.shared.bound_signal.borrow();
        if let Some(bound_signal) = bound_signal.as_ref() {
            let changed = bound_signal
                .writer
                .write(|ctx| bound_signal.signal.set_if_changed(ctx, value))
                .expect("the bound signal is alive while its view is mounted");
            self.keep_seed(bound_signal);
            return changed;
        }
        let mut initial = self.shared.initial.borrow_mut();
        let changed = *initial != value;
        if changed {
            *initial = value;
        }
        changed
    }

    /// Keep the seed of a later `bind` at the value the test last wrote: the
    /// earlier element is gone by the time a remount binds.
    fn keep_seed(&self, bound_signal: &BoundSignal<T>) {
        if let Ok(value) = bound_signal
            .writer
            .write(|ctx| bound_signal.signal.peek(ctx, T::clone))
        {
            *self.shared.initial.borrow_mut() = value;
        }
    }
}
