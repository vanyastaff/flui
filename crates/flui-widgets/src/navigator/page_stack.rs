//! A stack of pages that spans navigators (ADR-0443 §2): a Router's, whose
//! runs keep their pages on the navigators of their `Outlet`s.
//!
//! A navigator knows its own routes alone, so what lies below its bottom
//! page, or above the page an `Outlet` is built in, is the stack's to
//! answer. A page asks here before it asks its navigator.

use std::rc::{Rc, Weak};

use super::navigator::NavigatorHandle;
use super::result::ResultType;
use super::route::{AnyResult, RouteId};

/// The pages of one stack, wherever each is placed. A route that is not one
/// of them (a popup) is its navigator's alone.
pub(crate) trait PageStack {
    /// Whether `route` shows a page of this stack.
    fn owns(&self, route: RouteId) -> bool;

    /// Whether an entry lies below the one the page `route` stands for: its
    /// own, or, for a page that shows several, the topmost of them.
    fn can_pop(&self, route: RouteId) -> bool;

    /// Whether a swipe may take the page `route` off: it stands for one entry,
    /// and the page an `Outlet` shows for that entry lets it leave.
    fn swipes(&self, route: RouteId) -> bool;

    /// Take the top entry off, on the navigator that shows it, while `route`
    /// stands for that entry, with the value taken out of `result` for the
    /// entry's result. Answers whether it went; the error is what the entry
    /// returns, when `result` holds a value of another type.
    fn pop(&self, route: RouteId, result: &mut Option<AnyResult>) -> Result<bool, ResultType>;

    /// What the top entry `route` stands for returns; `None` for a route that
    /// is no page of this stack.
    fn result_type(&self, route: RouteId) -> Option<ResultType>;

    /// Give the value to the result of the entry that leaves with the page
    /// `route`, which was popped with it. Leaves it when nobody waits for a
    /// value of its type. Answers whether `route` is a page of this stack.
    /// Runs no code of the application.
    fn give_result(&self, route: RouteId, value: &mut Option<AnyResult>) -> bool;

    /// Ask the top entry to leave, honouring the scopes of its pages, while
    /// `route` stands for it. Answers whether the request was handled.
    fn maybe_pop(&self, route: RouteId) -> bool;

    /// Whether `route` is the page of the top entry itself, so a pop of it by
    /// its navigator takes that entry and asks its scopes. A shell is not,
    /// nor is the top page of an `Outlet` that has yet to place the entry.
    fn is_top_page(&self, route: RouteId) -> bool;

    /// Whether [`maybe_pop_top`](Self::maybe_pop_top) would handle a Back.
    fn handles_back(&self) -> bool;

    /// [`maybe_pop`](Self::maybe_pop) for the top entry, whichever page
    /// stands for it.
    fn maybe_pop_top(&self) -> bool;

    /// The outermost navigator of the stack, which holds the popups its pages
    /// open: above every shell, so a barrier covers what the shells draw too.
    /// `None` once it is gone.
    fn popup_host(&self) -> Option<NavigatorHandle>;
}

/// Whose the pages of a navigator are.
#[derive(Default)]
pub(crate) enum PagesOf {
    /// The navigator's own: it shows no part of a [`PageStack`].
    #[default]
    Navigator,
    /// A stack's, which may span other navigators.
    Stack(Weak<dyn PageStack>),
    /// A stack's that let them go, as a run leaves its Router: they stay on
    /// the navigator for their exit, and `PageHandle::push_popup` refuses them.
    Released,
}

/// The stack `route`, on `navigator`, is a page of.
pub(super) fn stack_of(navigator: &NavigatorHandle, route: RouteId) -> Option<Rc<dyn PageStack>> {
    navigator.page_stack().filter(|stack| stack.owns(route))
}

/// The `Output` of a page of a stack: it has no value, so whatever the page is
/// popped with goes to the entry it shows, which owns the result
/// ([`PageStack::give_result`]).
pub(crate) enum OfEntry {}
