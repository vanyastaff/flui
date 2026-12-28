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
use crate::navigator::maybe_pop::{PopAnswer, PopRequest};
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
    ///
    /// Refuses a value of another type than what is on top returns.
    fn ask_top(&self, request: &mut PopRequest) -> Result<PopAnswer, RouterError> {
        let _editing = self.editable()?;
        // The Back was for the page a panic left on the screen, and that page
        // has left now.
        if self.catch_up_top() {
            return Ok(PopAnswer::Stayed);
        }
        let outer = self.navigator()?;
        if !self.top_returns(&outer, None, request.value.as_ref())? {
            return Ok(PopAnswer::Stayed);
        }
        if let Some(covered) = self.covering_popup() {
            return Ok(covered.ask_to_pop(request));
        }
        if self.top_is_unplaced() {
            if self.blocks_navigator_pop() {
                return Ok(PopAnswer::Stayed);
            }
            if self.pop_unplaced(&mut request.value) {
                return Ok(PopAnswer::Popped);
            }
        }
        let top = self.top_key();
        // A page `Branches` shows in a slot above another leaves without the
        // shells around it, so none of those is asked.
        let slot = self.depth_of_slot_below();
        let answer = self
            .placements_inside(slot.unwrap_or(0))
            .iter()
            .map(|inner| inner.ask_to_pop(request))
            .find(|answer| *answer != PopAnswer::Unhandled);
        let answer = match answer {
            Some(answer) => answer,
            None if slot.is_none() => outer.ask_to_pop(request),
            // What was asked may have navigated, as a blocker may.
            None if self.top_key() == top => {
                if self.blocks_navigator_pop()
                    || self.top_key() != top
                    || !self.pop_slot(&mut request.value)
                {
                    PopAnswer::Stayed
                } else {
                    PopAnswer::Popped
                }
            }
            None => PopAnswer::Stayed,
        };
        Ok(match answer {
            // The page a run shows for its last entry stays on its navigator
            // when the shell leaves with it, so the stack tells.
            PopAnswer::Refused { left: false } => PopAnswer::Refused {
                left: !self
                    .stack
                    .borrow()
                    .iter()
                    .any(|entry| Some(entry.key) == top),
            },
            answer => answer,
        })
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

    fn is_kept_hidden(&self, route: RouteId) -> bool {
        let Some(shown) = self.pages.borrow().get(&route).copied() else {
            return false;
        };
        self.slot_is_hidden(shown)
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
        self.claim(entry)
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

    fn ask_to_pop(
        &self,
        route: RouteId,
        request: &mut PopRequest,
    ) -> Result<PopAnswer, ResultType> {
        // An edit refused because the Router unmounted, builds or decides, asks
        // nobody.
        let Ok(_editing) = self.editable() else {
            return Ok(PopAnswer::Unhandled);
        };
        // As a system Back: see `ask_top`.
        if self.catch_up_top() {
            return Ok(PopAnswer::Stayed);
        }
        if !self.stands_for_top(route) {
            return Ok(PopAnswer::Unhandled);
        }
        match self.ask_top(request) {
            Ok(answer) => Ok(answer),
            Err(RouterError::ResultType { declared, .. }) => Err(declared),
            Err(_) => Ok(PopAnswer::Unhandled),
        }
    }

    fn ask_top_to_pop(&self, request: &mut PopRequest) -> PopAnswer {
        // As above.
        self.ask_top(request).unwrap_or(PopAnswer::Unhandled)
    }

    fn popup_host(&self) -> Option<NavigatorHandle> {
        self.navigator().ok()
    }

    fn blocks_pop(&self) -> bool {
        self.blocks_navigator_pop()
    }
}
