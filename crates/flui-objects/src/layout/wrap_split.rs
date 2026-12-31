//! [`WrapSplit`]: how many children a `RenderWrap` with a maximum number of runs shows and how
//! many it hides, written when its layout commits and read by the widget that shows the wrap,
//! with the wake that widget installs to hear of a change.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::panic::Obligation;
use flui_rendering::layout::{Decides, Verdict};

/// How the last measured layout of a `RenderWrap` split its children: how many leading children
/// it shows and how many after them it hides. The overflow indicator, when the wrap has one, is
/// in neither count. A clone shares the same record.
///
/// A layout of the wrap is its only writer, and only a layout whose runs read no stand-in for a
/// child's size writes it. The widget that labels the indicator installs a wake with
/// [`set_wake`](Self::set_wake) when it is created. The wake runs once a frame, after its layout,
/// when the record holds the new split and nobody holds a borrow of it. It runs when either number
/// differs from the one before, and otherwise only to deliver a change still owed: one written while
/// no wake was installed, or one whose wake panicked. After a panic the next frame lays the wrap out
/// again, and what the layout placed stays shown until then.
#[derive(Clone, Default)]
pub struct WrapSplit {
    inner: Rc<SplitState>,
}

#[derive(Default)]
pub(super) struct SplitState {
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

    /// Who a layout tells what it decided.
    pub(super) const fn record(&self) -> &Rc<SplitState> {
        &self.inner
    }
}

/// Two are equal where they share a record.
impl PartialEq for WrapSplit {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

/// How many children a layout shows and how many it hides.
impl Decides<(usize, usize)> for SplitState {
    fn decide(&self, asked: (usize, usize)) -> Verdict {
        if self.counts.replace(Some(asked)) != Some(asked) {
            self.owed.set(true);
        }
        // Lent to nobody while it runs, since it is user code.
        let wake = self.wake.borrow().clone();
        if let Some(wake) = wake
            && let Some(delivery) = Obligation::take(&self.owed)
        {
            wake();
            delivery.discharge();
        }
        Verdict::Taken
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
