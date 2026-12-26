//! [`Restore`]: the state a [`Router`](super::Router) opens on instead of its
//! floor (ADR-0443 §4).

use super::routable::Routable;
use super::router::clone_routes;
use crate::support::retirement::RetiredValues;

/// A saved stack for [`Router::restore`](super::Router::restore) to open on.
///
/// An application saves what [`RouterHandle::stack`](super::RouterHandle::stack)
/// reads, in a form of its own, and reads it back as untrusted input: a path
/// may no longer parse, or name what is gone. What it does then is its choice;
/// a stack with one page missing reads oddly, so an empty one, which opens the
/// floor, is the safe one.
///
/// ```
/// # use flui_widgets::prelude::*; use flui_widgets::{Restore, Routable, Router};
/// fn reopened<R: Routable>(floor: R, saved: Vec<R>) -> Router<R> {
///     Router::new(floor, |_route, _ctx| Text::new("a page").into_view().boxed())
///         .restore(Restore::new(saved))
/// }
/// ```
pub struct Restore<R> {
    stack: RetiredValues<R>,
}

impl<R: Routable> Restore<R> {
    /// Open on `stack`, bottom to top. An empty one restores nothing: the router
    /// opens as it would without it.
    #[must_use]
    pub fn new(stack: Vec<R>) -> Self {
        Self {
            stack: RetiredValues(stack),
        }
    }

    /// The stack to open on, bottom to top.
    pub(super) fn stack(&self) -> &[R] {
        &self.stack.0
    }
}

impl<R: Routable> Clone for Restore<R> {
    fn clone(&self) -> Self {
        Self::new(clone_routes(self.stack().iter()))
    }
}

impl<R: Routable> std::fmt::Debug for Restore<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restore")
            .field("stack", &super::router::paths(self.stack().iter()))
            .finish()
    }
}
