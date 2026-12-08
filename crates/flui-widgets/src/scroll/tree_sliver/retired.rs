//! What a tree's model lets go of while it is borrowed: the application's values (nodes, rows,
//! a replaced roster) and the animations that hold them, whose `Drop` is code the tree does not
//! own (ADR-0287).
//!
//! A value is [kept](Retired::keep) until the model's borrow ends, where
//! [`Retired::release_into`] queued its release. A value the model may still hand on is
//! [held](Retired::hold): a panic that unwinds past it keeps it instead of dropping it.

use std::any::Any;
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, Outbox};

/// The values a model let go of and has not released yet.
#[derive(Clone, Default)]
pub(super) struct Retired {
    kept: Rc<RefCell<Vec<Box<dyn Any>>>>,
}

impl Retired {
    /// Keeps `value` until the model is not borrowed.
    pub(super) fn keep(&self, value: impl Any) {
        self.kept.borrow_mut().push(Box::new(value));
    }

    /// `value`, kept when it is dropped: by a panic that unwinds past it, or at the end of its
    /// scope.
    pub(super) fn hold<T: Any>(&self, value: T) -> Held<T> {
        Held {
            value: Some(value),
            retired: self.clone(),
        }
    }

    /// Queues the release of everything kept by the time the model's borrow ends, whether the
    /// change that queued it returns or panics. Each value is released on its own, and the
    /// first panic of a `Drop` is resumed once every value is released.
    pub(super) fn release_into(&self, outbox: &mut Outbox) {
        outbox.release(Release(self.clone()));
    }
}

/// Releases what a [`Retired`] keeps when it is dropped.
struct Release(Retired);

impl Drop for Release {
    fn drop(&mut self) {
        // Taken before the first `Drop` runs: a value's `Drop` may change the model, which
        // keeps what that change retires.
        let kept = std::mem::take(&mut *self.0.kept.borrow_mut());
        let mut first = FirstPanic::new();
        for value in kept {
            first.retire(value);
        }
        first.resume();
    }
}

/// A value its [`Retired`] keeps when it is dropped (see [`Retired::hold`]).
pub(super) struct Held<T: Any> {
    value: Option<T>,
    retired: Retired,
}

impl<T: Any> Held<T> {
    /// The value, no longer held.
    pub(super) fn take(mut self) -> T {
        self.value
            .take()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> Deref for Held<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
            .as_ref()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> DerefMut for Held<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value
            .as_mut()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> Drop for Held<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.retired.keep(value);
        }
    }
}
