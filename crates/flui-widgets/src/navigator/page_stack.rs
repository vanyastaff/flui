//! A stack of pages that spans navigators (ADR-0443 §2): a Router's, whose
//! runs keep their pages on the navigators of their `Outlet`s.
//!
//! A navigator knows its own routes alone, so what lies below its bottom
//! page, or above the page an `Outlet` is built in, is the stack's to
//! answer. A page asks here before it asks its navigator.

use std::rc::Rc;

use super::navigator::NavigatorHandle;
use super::route::RouteId;

/// The pages of one stack, wherever each is placed. A route that is not one
/// of them (a popup) is its navigator's alone.
pub(crate) trait PageStack {
    /// Whether `route` shows a page of this stack.
    fn owns(&self, route: RouteId) -> bool;

    /// Whether an entry lies below the one the page `route` stands for: its
    /// own, or, for a page that shows several, the topmost of them.
    fn can_pop(&self, route: RouteId) -> bool;

    /// Whether `route` stands for one entry, so its exit takes that entry
    /// and no other: what a swipe back needs.
    fn is_one_entry(&self, route: RouteId) -> bool;

    /// Take the top entry off with `pop`, on the navigator that shows it,
    /// while `route` stands for that entry. Answers whether it went.
    fn pop(&self, route: RouteId, pop: &mut dyn FnMut(&NavigatorHandle) -> bool) -> bool;

    /// Ask the top entry to leave, honouring the scopes of its pages, while
    /// `route` stands for it. Answers whether the request was handled.
    fn maybe_pop(&self, route: RouteId) -> bool;

    /// Take the top entry off when no page shows it yet: the page of its
    /// navigator that a pop would take stands for others too.
    fn pop_unplaced(&self) -> bool;
}

/// The stack `route`, on `navigator`, is a page of.
pub(super) fn stack_of(navigator: &NavigatorHandle, route: RouteId) -> Option<Rc<dyn PageStack>> {
    navigator.page_stack().filter(|stack| stack.owns(route))
}
