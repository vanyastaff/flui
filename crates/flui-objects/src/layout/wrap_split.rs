//! [`WrapSplit`]: how many children a `RenderWrap` with a maximum number of runs shows and how
//! many it hides, written when its layout commits and read by the widget that shows the wrap,
//! with the wake that widget installs to hear of a change.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::panic::Obligation;

/// How the last measured layout of a `RenderWrap` split its children: how many leading children
/// it shows and how many after them it hides. The overflow indicator, when the wrap has one, is
/// in neither count. A clone shares the same record.
///
/// A layout of the wrap is its only writer, and only a layout whose runs read no stand-in for a
/// child's size writes it. The widget that labels the indicator installs a wake with
/// [`set_wake`](Self::set_wake) when it is created. The wake runs inside layout, after the record
/// holds the new split and before the wrap writes what it shows, its overflow answer and the
/// room for its indicator, with no borrow of the record held, so it records state and schedules
/// work and does not change the tree; a wake that panics fails the layout, which leaves the wrap
/// showing nothing and the record holding the new split. It runs when the split a
/// layout writes differs from the one written before it, in either number, and a layout that
/// writes the same split runs it only to deliver a change still owed: a change written while no
/// wake is installed, or one whose wake panicked, is delivered by the next measured layout. A
/// wrap the panic poisoned is laid out again once it or a node below it is marked.
#[derive(Clone, Default)]
pub struct WrapSplit {
    inner: Rc<SplitState>,
}

#[derive(Default)]
struct SplitState {
    /// The shown count and the hidden count of the last measured layout.
    counts: Cell<Option<(usize, usize)>>,
    /// A change not yet delivered to a wake that returned.
    owed: Cell<bool>,
    wake: RefCell<Option<Rc<dyn Fn()>>>,
}

impl WrapSplit {
    /// A record no layout has written.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many leading children the last measured layout showed, `None` before the first.
    #[must_use]
    pub fn shown(&self) -> Option<usize> {
        self.inner.counts.get().map(|(shown, _)| shown)
    }

    /// How many children after the shown ones the last measured layout hid, the indicator not
    /// counted: `None` before the first, zero while every child fits.
    #[must_use]
    pub fn hidden(&self) -> Option<usize> {
        self.inner.counts.get().map(|(_, hidden)| hidden)
    }

    /// Installs the wake a change of the split runs, or removes it with `None`. The replaced
    /// wake is dropped after the record lets go of it.
    pub fn set_wake(&self, wake: Option<Rc<dyn Fn()>>) {
        let replaced = self.inner.wake.replace(wake);
        drop(replaced);
    }

    /// Writes what a measured layout decided and runs the wake if a change is owed.
    pub(crate) fn commit(&self, shown: usize, hidden: usize) {
        if self.inner.counts.replace(Some((shown, hidden))) != Some((shown, hidden)) {
            self.inner.owed.set(true);
        }
        let Some(wake) = self.inner.wake.borrow().clone() else {
            return;
        };
        if let Some(delivery) = Obligation::take(&self.inner.owed) {
            wake();
            delivery.discharge();
        }
    }
}

impl fmt::Debug for WrapSplit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WrapSplit")
            .field("shown", &self.shown())
            .field("hidden", &self.hidden())
            .field("owed", &self.inner.owed.get())
            .field("wake", &self.inner.wake.borrow().is_some())
            .finish()
    }
}
