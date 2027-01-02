//! The elements that left the tree and wait for their memory to be freed (ADR-0541).

use super::BuildOwner;
use crate::tree::ElementNode;

impl BuildOwner {
    /// Hands out the element that left the tree last of those that wait to be freed, for the
    /// caller to destroy with no borrow of this owner or of its tree held.
    ///
    /// Its hooks have run and its state is dropped; what is left are its view and its own memory,
    /// which no ID reaches. A runtime takes these after the frame. What nobody takes is destroyed
    /// with the owner.
    ///
    /// ```
    /// use flui_view::__runtime::BuildOwner;
    ///
    /// let mut owner = BuildOwner::new();
    /// // … build, and remove elements …
    /// while let Some(element) = owner.take_retired() {
    ///     drop(element);
    /// }
    /// ```
    pub fn take_retired(&mut self) -> Option<ElementNode> {
        self.retired_stack.take_newest()
    }

    /// How many elements left the tree and wait to be freed.
    #[must_use]
    pub const fn retired_count(&self) -> usize {
        self.retired_stack.len()
    }
}
