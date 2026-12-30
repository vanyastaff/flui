//! A stack of pages that spans navigators (ADR-0443 §2): a Router's, whose
//! runs keep their pages on the navigators of their `Outlet`s.
//!
//! A navigator knows its own routes alone, so what lies below its bottom
//! page, or above the page an `Outlet` is built in, is the stack's to
//! answer. A page asks here before it asks its navigator.

use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;

use super::awaited_result::AwaitedResult;
use super::maybe_pop::{PopAnswer, PopRequest};
use super::navigator::NavigatorHandle;
use super::pop_scope::PopEntryRegistry;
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

    /// What `route` returns when it leaves: the type of its entry, or, for a
    /// shell, of the bottom entry, which leaves with it. `None` for a route
    /// that is no page of this stack.
    fn result_type(&self, route: RouteId) -> Option<ResultType>;

    /// Take the result of the entry whose type [`result_type`](Self::result_type)
    /// answers, as the page `route` leaves; `None` when nobody waits for
    /// one. Runs no code of the application.
    fn claim_result(&self, route: RouteId) -> Option<Box<dyn AwaitedResult>>;

    /// The scopes inside `route`, innermost first, that hear it leave: of the pages
    /// the `Outlet`s of a shell show for its last entry, or of every entry an
    /// edit took off with it.
    fn scopes_inside(&self, route: RouteId) -> Vec<PopEntryRegistry>;

    /// Ask the top entry to leave with the value of `request`, honouring the
    /// scopes of its pages, while `route` stands for it. The error is what the
    /// entry returns, when `request` holds a value of another type.
    fn ask_to_pop(&self, route: RouteId, request: &mut PopRequest)
    -> Result<PopAnswer, ResultType>;

    /// Whether `route` is the page of the top entry itself, so a pop of it by
    /// its navigator takes that entry and asks its scopes. A shell is not,
    /// nor is the top page of an `Outlet` that has yet to place the entry.
    fn is_top_page(&self, route: RouteId) -> bool;

    /// Whether the page `route` stays mounted in a slot `Branches` does not
    /// show: it is on top of its navigator, and still out of sight.
    fn is_kept_hidden(&self, route: RouteId) -> bool;

    /// Whether [`ask_top_to_pop`](Self::ask_top_to_pop) would handle a Back.
    fn handles_back(&self) -> bool;

    /// Ask the top entry to leave with no value, whichever page stands for it.
    fn ask_top_to_pop(&self, request: &mut PopRequest) -> PopAnswer;

    /// Whether `route` stands for a single entry that is currently the top
    /// entry of this stack (even if an inner `Outlet` page vetoes or has local
    /// history).
    fn stands_for_single_top_entry(&self, route: RouteId) -> bool {
        self.swipes(route)
    }

    /// Remove `route` from `navigator` even when covered, checking this stack's
    /// editability (`Router::guard` locking), declared `ResultType`, and active
    /// `NavigationBlocker`s on `route`.
    fn dismiss(
        &self,
        navigator: &NavigatorHandle,
        route: RouteId,
        result: &mut Option<AnyResult>,
    ) -> Result<bool, ResultType>;

    /// The outermost navigator of the stack, which holds the popups its pages
    /// open: above every shell, so a barrier covers what the shells draw too.
    /// `None` once it is gone.
    fn popup_host(&self) -> Option<NavigatorHandle>;

    /// Whether an active [`NavigationBlocker`](crate::NavigationBlocker) on
    /// this stack would currently block popping `route` (`None` for the active
    /// top page), evaluating predicates without firing `on_blocked` callbacks
    /// (for gesture admission checks).
    fn would_block_pop(&self, _route: Option<RouteId>) -> bool {
        false
    }

    /// Whether an active [`NavigationBlocker`](crate::NavigationBlocker) on
    /// this stack currently blocks popping `route` (`None` for the active top
    /// page), firing `on_blocked` callbacks and capturing any callback panic
    /// into `failure` so callers holding an undelivered `value: T` can return
    /// or retire it before resuming.
    fn blocks_pop_into(&self, _route: Option<RouteId>, _failure: &mut FirstPanic) -> bool {
        false
    }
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
/// ([`PageStack::claim_result`]).
pub(crate) enum OfEntry {}
