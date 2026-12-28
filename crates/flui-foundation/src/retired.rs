//! Values that left a tree and wait to be destroyed (ADR-0541 §2).

use crate::panic::FirstPanic;

/// The room an emptied queue keeps, in values: what a small removal needs again.
const KEPT_ROOM: usize = 256;

/// Values nothing can reach any more, in the order they left a tree, on their way to their
/// destructors.
///
/// The newest is destroyed first, whether [taken](Self::take_newest) or dropped with the queue. A
/// tree is left by its children before their parent, so the parent goes first: it lets go of what
/// it shares with its children, and each of them is destroyed on its own. The other way round the
/// parent, as the last holder, would destroy all of it in one destructor.
///
/// A value is handed out, not destroyed in place, so that its owner can end the borrow of the
/// queue first: a destructor is the application's code and may come back to the owner.
///
/// ```
/// use flui_foundation::Retired;
///
/// let mut retired = Retired::new();
/// retired.push("child");
/// retired.push("parent");
/// assert_eq!(retired.take_newest(), Some("parent"));
/// assert_eq!(retired.len(), 1);
/// ```
#[derive(Debug)]
pub struct Retired<T> {
    values: Vec<T>,
    /// Where the values begin that were added since the last [`end_pass`](Self::end_pass).
    pass: usize,
}

/// A position in a [`Retired`]: after the values it held when [`Retired::mark`] answered.
#[derive(Clone, Copy, Debug)]
pub struct RetiredMark(usize);

impl<T> Default for Retired<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Retired<T> {
    /// An empty queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            values: Vec::new(),
            pass: 0,
        }
    }

    /// How many values wait.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether no value waits.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Adds `value`, the newest from now on.
    pub fn push(&mut self, value: T) {
        self.values.push(value);
    }

    /// Moves all of `values` in, the last of them the newest from now on.
    pub fn append(&mut self, values: &mut Vec<T>) {
        self.values.append(values);
    }

    /// The position after the values that wait now, to name a group added from here on.
    #[must_use]
    pub const fn mark(&self) -> RetiredMark {
        RetiredMark(self.values.len())
    }

    /// Ends a pass of removals whose last group, the values added since `late`, left the tree
    /// later than they were let go: the group goes before every other value of the pass, as if it
    /// had left first.
    ///
    /// ```
    /// use flui_foundation::Retired;
    ///
    /// let mut retired = Retired::new();
    /// retired.push("parent");
    /// let late = retired.mark();
    /// retired.push("kept back child");
    /// retired.end_pass(late);
    /// assert_eq!(retired.take_newest(), Some("parent"));
    /// ```
    pub fn end_pass(&mut self, late: RetiredMark) {
        // A mark of an earlier pass counts all of this one.
        let group = self.values.len().saturating_sub(late.0.max(self.pass));
        self.values[self.pass..].rotate_right(group);
        self.pass = self.values.len();
    }

    /// Hands out the newest value, for the caller to destroy.
    pub fn take_newest(&mut self) -> Option<T> {
        let value = self.values.pop()?;
        self.pass = self.pass.min(self.values.len());
        if self.values.is_empty() {
            self.values.shrink_to(KEPT_ROOM);
        }
        Some(value)
    }
}

/// Destroys the values that wait, each on its own; the first panic of a destructor goes on once
/// all are destroyed.
impl<T> Drop for Retired<T> {
    fn drop(&mut self) {
        let mut failure = FirstPanic::new();
        while let Some(value) = self.values.pop() {
            failure.retire(value);
        }
        failure.resume();
    }
}
