//! A Router's stack as its pages see it, on the outer navigator and on every
//! `Outlet`'s (ADR-0443 §2): what a page's back button, its `pop` and a swipe
//! back act on.

use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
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
            if self.blocks_navigator_pop_into(None, &mut request.failure) {
                return Ok(PopAnswer::Refused { left: false });
            }
            if self.pop_unplaced(&mut request.value) {
                return Ok(PopAnswer::Popped);
            }
        }
        let top = self.top_key();
        let answer = self
            .top_placements()
            .iter()
            .map(|inner| inner.ask_to_pop(request))
            .find(|answer| *answer != PopAnswer::Unhandled);
        let answer = match answer {
            Some(answer) => answer,
            None => outer.ask_to_pop(request),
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

    /// Resolve the `(EntryKey, Rc<R>)` that owns `route`'s result: an entry
    /// within `places_of(route)` that currently has an awaited `push_for_result`
    /// completer if one exists, else the bottom entry `*places.start()` that
    /// opened `route`.
    fn result_entry_of(&self, route: RouteId) -> Option<(super::run::EntryKey, Rc<R>)> {
        let places = self.places_of(route)?;
        let stack = self.stack.borrow();
        let results = self.results.borrow();
        for idx in places.clone().rev() {
            if let Some(entry) = stack.get(idx)
                && results.iter().any(|(key, _)| *key == entry.key)
            {
                return Some((entry.key, Rc::clone(&entry.route)));
            }
        }
        let bottom = stack.get(*places.start())?;
        Some((bottom.key, Rc::clone(&bottom.route)))
    }

    /// Resolve the actual `(NavigatorHandle, RouteId)` to remove when `route`
    /// on `navigator` is dismissed: if removing `route`'s entries empties one
    /// or more enclosing `#[nest]` runs, escalate to the outermost emptied
    /// run's shell page on its host navigator so no empty shell remains and
    /// `Outlet`'s `Addressing::is_last_page` does not falsely refuse removal
    /// when another entry exists outside the run.
    fn dismiss_target(
        &self,
        navigator: &NavigatorHandle,
        route: RouteId,
    ) -> Option<(NavigatorHandle, RouteId)> {
        let places = self.places_of(route)?;
        let (first, last) = (*places.start(), *places.end());
        let escalated = {
            let stack = self.stack.borrow();
            let entry = stack.get(first)?;
            let mut found = None;
            for (idx, &run) in entry.runs.iter().enumerate() {
                let has_before = first > 0 && stack[first - 1].runs.contains(&run);
                let has_after = last + 1 < stack.len() && stack[last + 1].runs.contains(&run);
                if !has_before && !has_after {
                    let host_level = if idx == 0 {
                        None
                    } else {
                        Some(entry.runs[idx - 1])
                    };
                    found = Some((host_level, run));
                    break;
                }
            }
            found
        };
        let Some((host_level, emptied_run)) = escalated else {
            return Some((navigator.clone(), route));
        };
        let host_nav = match host_level {
            None => self.navigator().ok()?,
            Some(parent_run) => self.outlet_of(parent_run)?,
        };
        let shell_route = self
            .pages
            .borrow()
            .iter()
            .find_map(|(&id, &shown)| (shown == Shown::Shell(emptied_run)).then_some(id))?;
        Some((host_nav, shell_route))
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
        if !self.stands_for_single_top_entry(route) {
            return false;
        }
        // The page of the entry, and each shell between it and this one.
        self.outlets_inside(route).iter().all(|inner| {
            inner
                .current()
                .is_none_or(|page| self.owns(page) && inner.lets_leave(page))
        })
    }

    fn stands_for_single_top_entry(&self, route: RouteId) -> bool {
        let Some(places) = self.places_of(route) else {
            return false;
        };
        places.start() == places.end() && Some(*places.end()) == self.top_place()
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
        let (_, route_val) = self.result_entry_of(route)?;
        Some(route_val.result_type())
    }

    fn claim_result(&self, route: RouteId) -> Option<Box<dyn AwaitedResult>> {
        let (entry, _) = self.result_entry_of(route)?;
        let mut results = self.results.borrow_mut();
        let place = results.iter().position(|(key, _)| *key == entry)?;
        Some(results.remove(place).1)
    }

    fn dismiss(
        &self,
        navigator: &NavigatorHandle,
        route: RouteId,
        result: &mut Option<AnyResult>,
    ) -> Result<bool, ResultType> {
        let Ok(_editing) = self.editable() else {
            return Ok(false);
        };
        if !self.owns(route) {
            return Ok(false);
        }
        let Some((_, check_route)) = self.dismiss_target(navigator, route) else {
            return Ok(false);
        };
        if let Some(asked) = result.as_ref().map(AnyResult::result_type)
            && let Some(declared) = self.result_type(check_route)
        {
            if !self.owns(route) {
                return Ok(false);
            }
            if asked != declared {
                return Err(declared);
            }
        }
        let mut first = FirstPanic::new();
        let blocked = self.blocks_navigator_pop_into(Some(check_route), &mut first);
        if blocked || first.is_held() {
            first.retire(result.take());
            first.resume();
            return Ok(false);
        }
        let Some((target_nav, target_route)) = self.dismiss_target(navigator, route) else {
            first.retire(result.take());
            first.resume();
            return Ok(false);
        };
        let _suppress = self.suppress_nav_blockers();
        let _told = self.announce_on_exit();
        let inside = self.pages_inside(target_route);
        let removed = first
            .contain(|| target_nav.remove_route_erased(target_route, result.take()))
            .unwrap_or_default();
        if removed || !self.owns(target_route) {
            for (inner, page) in inside {
                first.contain(|| {
                    let _ = inner.remove_route(page);
                });
                if self.owns(page) {
                    first.contain(|| self.forget(page));
                }
            }
        }
        first.resume();
        Ok(removed)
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

    fn would_block_pop(&self, route: Option<RouteId>) -> bool {
        self.would_block_navigator_pop(route)
    }

    fn blocks_pop_into(&self, route: Option<RouteId>, failure: &mut FirstPanic) -> bool {
        self.blocks_navigator_pop_into(route, failure)
    }
}
