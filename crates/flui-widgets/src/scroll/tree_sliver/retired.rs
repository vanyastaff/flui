//! What a tree's model lets go of while it is borrowed: the application's values (nodes, rows,
//! a replaced roster) and the animations that hold them, whose `Drop` is code the tree does not
//! own (ADR-0287).
//!
//! A value is [kept](RetiredModelValues::keep) until the model's borrow ends, where
//! [`RetiredModelValues::release_into`] queued its release. A value the model may still hand on is
//! [held](RetiredModelValues::hold): a panic that unwinds past it keeps it instead of dropping it.

use std::any::Any;
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, Outbox};

/// The values a model let go of and has not released yet.
#[derive(Clone, Default)]
pub(super) struct RetiredModelValues {
    kept: Rc<RefCell<Vec<Box<dyn Any>>>>,
}

impl RetiredModelValues {
    /// Keeps `value` until the model is not borrowed.
    pub(super) fn keep(&self, value: impl Any) {
        self.kept.borrow_mut().push(Box::new(value));
    }

    /// `value`, kept when it is dropped: by a panic that unwinds past it, or at the end of its
    /// scope.
    pub(super) fn hold<T: Any>(&self, value: T) -> RetiringValue<T> {
        RetiringValue {
            value: Some(value),
            retired_model_values: self.clone(),
        }
    }

    /// Queues the release of everything kept by the time the model's borrow ends, whether the
    /// change that queued it returns or panics. Each value is released on its own, and the
    /// first panic of a `Drop` is resumed once every value is released.
    pub(super) fn release_into(&self, outbox: &mut Outbox) {
        outbox.release(Release(self.clone()));
    }
}

/// Releases what a [`RetiredModelValues`] keeps when it is dropped.
struct Release(RetiredModelValues);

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

/// A value its [`RetiredModelValues`] keeps when it is dropped (see [`RetiredModelValues::hold`]).
pub(super) struct RetiringValue<T: Any> {
    value: Option<T>,
    retired_model_values: RetiredModelValues,
}

impl<T: Any> RetiringValue<T> {
    /// The value, no longer held.
    pub(super) fn take(mut self) -> T {
        self.value
            .take()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> Deref for RetiringValue<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
            .as_ref()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> DerefMut for RetiringValue<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value
            .as_mut()
            .expect("BUG: a held value is taken once, by value")
    }
}

impl<T: Any> Drop for RetiringValue<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.retired_model_values.keep(value);
        }
    }
}
