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
        let stands_for = |entry: &RouterEntry<R>| shown.stands_for(entry);
        let stack = self.stack.borrow();
        let first = stack.iter().position(stands_for)?;
        let last = stack.iter().rposition(stands_for)?;
        Some(first..=last)
    }

    /// The place of the topmost entry whose page has not left: a navigator
    /// tells its pops to a page's scopes before the Router hears of them, and
    /// a scope that pops the page below acts on what the navigators show.
    fn top_place(&self) -> Option<usize> {
        let top = self.stack.borrow().len().checked_sub(1)?;
        let mut present = self.navigator().ok()?.present_route_ids();
        let outlets: Vec<_> = self
            .runs
            .borrow()
            .values()
            .filter_map(|record| record.outlet.as_ref()?.navigator())
            .collect();
        for outlet in outlets {
            present.extend(outlet.present_route_ids());
        }
        let pages = self.pages.borrow();
        let left: Vec<Shown> = pages
            .iter()
            .filter(|(id, _)| !present.contains(id))
            .map(|(_, shown)| *shown)
            .collect();
        let stack = self.stack.borrow();
        (0..=top).rev().find(|&place| {
            let entry = &stack[place];
            !left.iter().any(|shown| shown.stands_for(entry))
        })
    }

    /// Whether `route` stands for the top entry, after a sync a panic cut
    /// short has ended.
    fn stands_for_top(&self, route: RouteId) -> bool {
        self.catch_up_top();
        self.places_of(route)
            .is_some_and(|places| Some(*places.end()) == self.top_place())
    }

    /// Ask the top entry to leave, as a system Back does: the page the
    /// `Outlet` shows first, then, for the run's last entry, the shell, whose
    /// own scopes hear it. An entry no page shows yet has none to ask.
    fn ask_top(&self) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        self.catch_up_top();
        {
            let _told = self.announce_on_exit();
            if self.take_unplaced_top().is_some() {
                return Ok(true);
            }
        }
        if let Some(inner) = self.top_placement()
            && inner.maybe_pop()
        {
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
        let shell = matches!(self.pages.borrow().get(&route), Some(Shown::Shell(_)));
        let inner = shell.then(|| self.top_placement()).flatten();
        places.start() == places.end()
            && inner.is_none_or(|inner| {
                inner
                    .current()
                    .is_none_or(|page| self.owns(page) && inner.lets_leave(page))
            })
    }

    fn is_top_entry(&self, route: RouteId) -> bool {
        self.places_of(route).is_some_and(|places| {
            places.start() == places.end() && Some(*places.end()) == self.top_place()
        })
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
        let Ok(_editing) = self.editable() else {
            return false;
        };
        self.stands_for_top(route) && self.maybe_pop_top()
    }

    fn maybe_pop_top(&self) -> bool {
        // An edit refused because the Router unmounted, or builds, handles
        // nothing.
        self.ask_top().unwrap_or(false)
    }
}
