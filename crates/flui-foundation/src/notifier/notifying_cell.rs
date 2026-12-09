//! [`NotifyingCell`]: a `Copy` value one owner writes and its readers are told
//! about when it changes (ADR-0423 §1).

use std::cell::Cell;
use std::fmt;

use super::{ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription};

/// A `Copy` value one owner writes and its readers read when told it
/// changed, held inline in the allocation the owner shares with them.
///
/// [`get`](Self::get) reads by value and [`set`](Self::set) takes `&self`, so
/// a render object can hold the same `Rc` the owner writes through and read
/// the value at paint. [`ValueNotifier`](super::ValueNotifier) does not serve
/// there: its `set_value` takes `&mut self` and its `value` lends a reference.
/// An owner that paints several values keeps them as one record `T`, so one
/// `set` notifies once and a reader of several fields listens once.
///
/// The cell is not `Clone`: a clone would copy the value and share the
/// listeners, so two values would answer to one channel. Share what holds it.
///
/// ```
/// use std::{cell::Cell, rc::Rc};
///
/// use flui_foundation::{Listenable, NotifyingCell};
///
/// let cell = Rc::new(NotifyingCell::new(1_u32));
/// let seen = Rc::new(Cell::new(0));
/// let _listening = cell.listen({
///     let (cell, seen) = (Rc::clone(&cell), Rc::clone(&seen));
///     Rc::new(move || seen.set(cell.get()))
/// });
/// assert!(!cell.set(1), "an equal value notifies nothing");
/// assert!(cell.set(2));
/// assert_eq!(seen.get(), 2);
/// ```
pub struct NotifyingCell<T> {
    value: Cell<T>,
    changed: ChangeNotifier,
}

impl<T: Copy + PartialEq> NotifyingCell<T> {
    /// A cell holding `value`, with no listeners.
    #[must_use]
    pub fn new(value: T) -> Self {
        Self {
            value: Cell::new(value),
            changed: ChangeNotifier::new(),
        }
    }

    /// The value the last [`set`](Self::set) stored.
    #[must_use]
    #[inline]
    pub fn get(&self) -> T {
        self.value.get()
    }

    /// Stores `value`, then notifies the listeners when it differs from the
    /// value it replaced. Returns whether it differed.
    ///
    /// The value is stored before any listener runs and no borrow is held
    /// while they run (ADR-0287 §1), so a listener reads the new value and may
    /// call `set` again: that call notifies its own round before the rest of
    /// this one. A value unequal to itself (a NaN) notifies on every `set`.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a listener once every listener ran. The
    /// value stays stored.
    pub fn set(&self, value: T) -> bool {
        if self.value.replace(value) == value {
            return false;
        }
        self.changed.notify_listeners();
        true
    }
}

impl<T> Listenable for NotifyingCell<T> {
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.changed.listen_with_recovery(relay)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.changed.listen(listener)
    }
}

impl<T: Copy + fmt::Debug> fmt::Debug for NotifyingCell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotifyingCell")
            .field("value", &self.value.get())
            .field("listeners", &self.changed.len())
            .finish()
    }
}
