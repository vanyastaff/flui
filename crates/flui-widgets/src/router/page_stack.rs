//! A Router's stack as its pages see it, on the outer navigator and on every
//! `Outlet`'s (ADR-0443 §2): what a page's back button, its `pop` and a swipe
//! back act on.

use std::rc::Rc;

use super::handle::RouterError;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use super::run::{RunPath, Shown};
use crate::navigator::page_stack::PageStack;
use crate::navigator::route::AnyResult;
use crate::navigator::{NavigatorHandle, ResultType, RouteId};

impl<R: Routable> RouterShared<R> {
    /// The places in the stack of the entries `route` stands for: its own,
    /// or those of the run its shell shows. `None` for a popup, and once the
    /// page has left.
    fn places_of(&self, route: RouteId) -> Option<std::ops::RangeInclusive<usize>> {
        let shown = *self.pages.borrow().get(&route)?;
        let stands_for = |entry: &RouterEntry<R>| shown.stands_for(entry);
        let stack = self.stack.borrow();
        let first = stack.iter().position(stands_for)?;
        let last = stack.iter().rposition(stands_for)?;
        Some(first..=last)
    }

    /// The place of the top entry.
    fn top_place(&self) -> Option<usize> {
        self.stack.borrow().len().checked_sub(1)
    }

    /// Whether `route` stands for the top entry, after a sync a panic cut
    /// short has ended.
    fn stands_for_top(&self, route: RouteId) -> bool {
        self.catch_up_top();
        self.places_of(route)
            .is_some_and(|places| Some(*places.end()) == self.top_place())
    }

    /// Ask the popup that covers the top entry to leave, or the entry, as a
    /// system Back does: the page the innermost
    /// `Outlet` shows first, then, for a run's last entry, its shell, whose
    /// own scopes hear it. An entry no page shows yet has none to ask.
    fn ask_top(&self) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        // The Back was for the page a panic left on the screen, and that page
        // has left now.
        if self.catch_up_top() {
            return Ok(true);
        }
        if let Some(covered) = self.covering_popup() {
            return Ok(covered.maybe_pop());
        }
        {
            let _told = self.announce_on_exit();
            if self.take_unplaced_top().is_some() {
                return Ok(true);
            }
        }
        if self.top_placements().iter().any(NavigatorHandle::maybe_pop) {
            return Ok(true);
        }
        Ok(self.navigator()?.maybe_pop())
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

    fn swipes(&self, route: RouteId) -> bool {
        let Some(places) = self.places_of(route) else {
            return false;
        };
        if places.start() != places.end() || Some(*places.end()) != self.top_place() {
            return false;
        }
        let shown = self.pages.borrow().get(&route).copied();
        let Some(Shown::Shell(run)) = shown else {
            return true;
        };
        // The page of the entry, and each shell between it and this one.
        let inside = self.top_entry().map_or_else(RunPath::new, |top| {
            top.runs
                .into_iter()
                .skip_while(|held| *held != run)
                .collect()
        });
        inside
            .iter()
            .filter_map(|&run| self.outlet_of(run))
            .all(|inner| {
                inner
                    .current()
                    .is_none_or(|page| self.owns(page) && inner.lets_leave(page))
            })
    }

    fn is_top_page(&self, route: RouteId) -> bool {
        let entry = matches!(self.pages.borrow().get(&route), Some(Shown::Entry(_)));
        entry
            && self
                .places_of(route)
                .is_some_and(|places| Some(*places.end()) == self.top_place())
    }

    fn handles_back(&self) -> bool {
        // The top entry leaves its run's shell to the one below it.
        let stays_in_run = {
            let stack = self.stack.borrow();
            matches!(&stack[..], [.., below, top] if below.shared_depth(top) > 0)
        };
        stays_in_run
            || self
                .top_placements()
                .iter()
                .any(NavigatorHandle::handles_back)
            || self.navigator().is_ok_and(|outer| outer.handles_back())
    }

    fn pop(&self, route: RouteId, result: &mut Option<AnyResult>) -> Result<bool, ResultType> {
        // An edit refused because the Router unmounted, builds or decides, moves
        // nothing.
        let Ok(_editing) = self.editable() else {
            return Ok(false);
        };
        if !self.stands_for_top(route) {
            return Ok(false);
        }
        match self.pop_top(None, result) {
            Ok(popped) => Ok(popped),
            Err(RouterError::ResultType { declared, .. }) => Err(declared),
            Err(_) => Ok(false),
        }
    }

    fn result_type(&self, route: RouteId) -> Option<ResultType> {
        let places = self.places_of(route)?;
        let top = Rc::clone(&self.stack.borrow().get(*places.end())?.route);
        Some(top.result_type())
    }

    fn give_result(&self, route: RouteId, value: &mut Option<AnyResult>) -> bool {
        let left = self
            .places_of(route)
            .and_then(|places| Some(self.stack.borrow().get(*places.end())?.key));
        let Some(entry) = left else {
            return false;
        };
        *value = value.take().and_then(|value| self.give(entry, value));
        true
    }

    fn maybe_pop(&self, route: RouteId) -> bool {
        let Ok(_editing) = self.editable() else {
            return false;
        };
        // As a system Back: see `ask_top`.
        self.catch_up_top() || (self.stands_for_top(route) && self.maybe_pop_top())
    }

    fn maybe_pop_top(&self) -> bool {
        // An edit refused because the Router unmounted, builds or decides, handles
        // nothing.
        self.ask_top().unwrap_or(false)
    }

    fn popup_host(&self) -> Option<NavigatorHandle> {
        self.navigator().ok()
    }
}
