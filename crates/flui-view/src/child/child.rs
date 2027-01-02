//! Single child wrapper.
//!
//! Provides an ergonomic wrapper for Views with a single optional child.

use crate::seq::TuplePlace;
use crate::view::{BoxedView, View};

/// A wrapper for a single optional child View.
///
/// This provides a consistent API for Views that accept one child,
/// handling both the case where a child is present and where it's absent.
///
/// # Example
///
/// ```rust,ignore
/// use flui_view::{Child, View};
///
/// struct Container {
///     child: Child,
/// }
///
/// impl Container {
///     pub fn new() -> Self {
///         Self { child: Child::empty() }
///     }
///
///     pub fn child(mut self, child: impl View) -> Self {
///         self.child = Child::some(child);
///         self
///     }
/// }
/// ```
#[derive(Default, Clone)]
pub struct Child {
    inner: Option<BoxedView>,
}

impl Child {
    /// Create an empty Child (no child view).
    pub fn empty() -> Self {
        Self { inner: None }
    }

    /// Create a Child with the given View.
    pub fn some(view: impl View) -> Self {
        Self {
            inner: Some(only_child(view)),
        }
    }

    /// Create a Child from an optional View.
    pub fn from_option(view: Option<impl View>) -> Self {
        Self {
            inner: view.map(only_child),
        }
    }

    /// Check if this Child has a view.
    pub fn is_some(&self) -> bool {
        self.inner.is_some()
    }

    /// Check if this Child is empty.
    pub fn is_none(&self) -> bool {
        self.inner.is_none()
    }

    /// The child view if present, shared as the `BoxedView` this holds.
    pub fn as_ref(&self) -> Option<&BoxedView> {
        self.inner.as_ref()
    }

    /// Get the inner BoxedView if present.
    pub fn into_inner(self) -> Option<BoxedView> {
        self.inner
    }

    /// Take the child, leaving None in its place.
    pub fn take(&mut self) -> Option<BoxedView> {
        self.inner.take()
    }

    /// Replace the child with a new one, returning the old.
    pub fn replace(&mut self, view: impl View) -> Option<BoxedView> {
        self.inner.replace(only_child(view))
    }
}

impl std::fmt::Debug for Child {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Child")
            .field("has_child", &self.inner.is_some())
            .finish()
    }
}

impl<V: View> From<V> for Child {
    fn from(view: V) -> Self {
        Child::some(view)
    }
}

impl<V: View> From<Option<V>> for Child {
    fn from(view: Option<V>) -> Self {
        Child::from_option(view)
    }
}

/// `view` erased, without the place it had among the children of another parent: it has no sibling
/// here to be told from.
fn only_child(view: impl View) -> BoxedView {
    BoxedView::new(view).at_place(TuplePlace::NONE)
}
