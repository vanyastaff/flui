//! A value that tells its readers whether it is still the one they read.

use std::cell::OnceCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

/// A value and the stamp of the state it is in. Borrowing the value mutably ends the stamp,
/// whether or not the borrower changes anything, so a reader that holds an equal stamp read this
/// value as it is now.
#[derive(Debug)]
pub(crate) struct Stamped<T> {
    value: T,
    /// Made when first asked for: a value nobody stamps allocates nothing.
    stamp: OnceCell<Stamp>,
}

/// Stands for one state of one [`Stamped`] value. Two are equal when they are one allocation, and
/// a holder keeps it from being taken for a later state, of that value or of another.
#[derive(Debug, Clone)]
pub(crate) struct Stamp(Rc<()>);

impl PartialEq for Stamp {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Stamped<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            value,
            stamp: OnceCell::new(),
        }
    }

    /// The state the value is in now.
    pub(crate) fn stamp(&self) -> Stamp {
        self.stamp.get_or_init(|| Stamp(Rc::new(()))).clone()
    }
}

impl<T> Deref for Stamped<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Stamped<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.stamp.take();
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_lasts_until_the_value_is_borrowed_mutably() {
        let mut one = Stamped::new(1);
        let other = Stamped::new(1);
        let first = one.stamp();
        assert_eq!((one.stamp(), *one), (first.clone(), 1), "a read keeps it");
        assert_ne!(other.stamp(), first, "another value's");
        *one += 1;
        assert_ne!(one.stamp(), first);
    }
}
