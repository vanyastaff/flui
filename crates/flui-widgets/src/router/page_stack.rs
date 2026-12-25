//! A Router's stack as its pages see it, on the outer navigator and on every
//! `Outlet`'s (ADR-0443 §2): what a page's back button, its `pop` and a swipe
//! back act on.

use super::handle::RouterError;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use super::run::Shown;
use crate::navigator::page_stack::PageStack;
use crate::navigator::{NavigatorHandle, RouteId};

impl<R: Routable> RouterShared<R> {
    /// The places in the stack of the entries `route` stands for: its own,
    /// or those of the run its shell shows. `None` for a popup, and once the
    /// page has left.
    fn places_of(&self, route: RouteId) -> Option<std::ops::RangeInclusive<usize>> {
        let shown = *self.pages.borrow().get(&route)?;
        let stands_for = |entry: &RouterEntry<R>| match shown {
            Shown::Entry(key) => entry.key == key,
            Shown::Shell(run) => entry.runs.contains(&run),
        };
        let stack = self.stack.borrow();
        let first = stack.iter().position(stands_for)?;
        let last = stack.iter().rposition(stands_for)?;
        Some(first..=last)
    }

    /// Whether `route` stands for the top entry, after a sync a panic cut
    /// short has ended.
    fn stands_for_top(&self, route: RouteId) -> bool {
        self.catch_up_top();
        let top = self.stack.borrow().len().checked_sub(1);
        self.places_of(route)
            .is_some_and(|places| Some(*places.end()) == top)
    }

    fn maybe_pop_top(&self, route: RouteId) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        if !self.stands_for_top(route) {
            return Ok(false);
        }
        // The page the `Outlet` shows first, then, for the run's last entry,
        // the shell, whose own scopes hear it: the order of a system Back.
        if let Some(inner) = self.top_placement()
            && inner.maybe_pop()
        {
            return Ok(true);
        }
        Ok(self.pop_unplaced() || self.navigator()?.maybe_pop())
    }
}

impl<R: Routable> PageStack for RouterShared<R> {
    fn owns(&self, route: RouteId) -> bool {
        self.pages.borrow().contains_key(&route)
    }

    fn can_pop(&self, route: RouteId) -> bool {
        self.places_of(route)
            .is_some_and(|places| *places.end() > 0)
    }

    fn is_one_entry(&self, route: RouteId) -> bool {
        self.places_of(route)
            .is_some_and(|places| places.start() == places.end())
    }

    fn pop(&self, route: RouteId, pop: &mut dyn FnMut(&NavigatorHandle) -> bool) -> bool {
        // An edit refused because the Router unmounted, or builds, moves
        // nothing.
        let Ok(_editing) = self.editable() else {
            return false;
        };
        self.stands_for_top(route) && self.pop_top(None, pop).unwrap_or(false)
    }

    fn maybe_pop(&self, route: RouteId) -> bool {
        self.maybe_pop_top(route).unwrap_or(false)
    }

    fn pop_unplaced(&self) -> bool {
        let Ok(_editing) = self.editable() else {
            return false;
        };
        let _told = self.announce_on_exit();
        self.take_unplaced_top().is_some()
    }
}
