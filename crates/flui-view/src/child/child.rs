//! Single child wrapper.
//!
//! Provides an ergonomic wrapper for Views with a single optional child.

use std::rc::Rc;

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
    /// Without the place a [`BoxedView`] has among siblings: an only child has none.
    inner: Option<Rc<dyn View>>,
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

    /// The child view if present, sharing the allocation this holds.
    pub fn get(&self) -> Option<BoxedView> {
        self.inner.clone().map(BoxedView::unplaced)
    }

    /// Get the inner BoxedView if present.
    pub fn into_inner(self) -> Option<BoxedView> {
        self.inner.map(BoxedView::unplaced)
    }

    /// Take the child, leaving None in its place.
    pub fn take(&mut self) -> Option<BoxedView> {
        self.inner.take().map(BoxedView::unplaced)
    }

    /// Replace the child with a new one, returning the old.
    pub fn replace(&mut self, view: impl View) -> Option<BoxedView> {
        self.inner
            .replace(only_child(view))
            .map(BoxedView::unplaced)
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
fn only_child(view: impl View) -> Rc<dyn View> {
    BoxedView::new(view).into_shared()
}

const _: () = assert!(size_of::<Child>() == size_of::<Rc<dyn View>>());

/// The only child of a render view, in either form a view stores one in. It is handed on without
/// a place: it has no sibling to be told from.
pub trait OnlyChild {
    /// The child, if there is one.
    fn only_child(&self) -> Option<BoxedView>;
}

impl OnlyChild for Child {
    fn only_child(&self) -> Option<BoxedView> {
        self.get()
    }
}

impl OnlyChild for Option<BoxedView> {
    fn only_child(&self) -> Option<BoxedView> {
        self.clone()
            .map(|child| BoxedView::unplaced(child.into_shared()))
    }
}
