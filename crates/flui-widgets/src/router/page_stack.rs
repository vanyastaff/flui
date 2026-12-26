//! A Router's stack as its pages see it, on the outer navigator and on every
//! `Outlet`'s (ADR-0443 §2): what a page's back button, its `pop` and a swipe
//! back act on.

use std::rc::Rc;

use smallvec::SmallVec;

use super::handle::RouterError;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use super::run::{RunPath, Shown};
use crate::navigator::awaited_result::AwaitedResult;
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

    /// The navigators of the `Outlet`s inside `route` that show the topmost
    /// entry it stands for, innermost first; none for a page of an entry.
    fn outlets_inside(&self, route: RouteId) -> SmallVec<[NavigatorHandle; 3]> {
        let shown = self.pages.borrow().get(&route).copied();
        let Some(Shown::Shell(run)) = shown else {
            return SmallVec::new();
        };
        let Some(places) = self.places_of(route) else {
            return SmallVec::new();
        };
        let runs = self
            .stack
            .borrow()
            .get(*places.end())
            .map_or_else(RunPath::new, |entry| entry.runs.clone());
        runs.iter()
            .rev()
            .take_while(|held| **held != run)
            .chain(std::iter::once(&run))
            .filter_map(|&run| self.outlet_of(run))
            .collect()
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
        // The page of the entry, and each shell between it and this one.
        self.outlets_inside(route).iter().all(|inner| {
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
        let bottom = Rc::clone(&self.stack.borrow().get(*places.start())?.route);
        Some(bottom.result_type())
    }

    fn claim_result(&self, route: RouteId) -> Option<Box<dyn AwaitedResult>> {
        let places = self.places_of(route)?;
        let entry = self.stack.borrow().get(*places.end())?.key;
        let mut results = self.results.borrow_mut();
        let place = results.iter().position(|(key, _)| *key == entry)?;
        Some(results.remove(place).1)
    }

    fn pages_inside(&self, route: RouteId) -> Vec<(NavigatorHandle, RouteId)> {
        self.outlets_inside(route)
            .into_iter()
            .filter_map(|inner| {
                let page = inner.current().filter(|page| self.owns(*page))?;
                Some((inner, page))
            })
            .collect()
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
