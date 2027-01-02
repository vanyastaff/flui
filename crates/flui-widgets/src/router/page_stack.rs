//! A Router's stack as its pages see it, on the outer navigator and on every
//! `Outlet`'s (ADR-0443 §2): what a page's back button, its `pop` and a swipe
//! back act on.

use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use super::handle::RouterError;
use super::placement::Inside;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use super::run::PageContents;
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::maybe_pop::{PopAnswer, PopRequest};
use crate::navigator::page_stack::PageStack;
use crate::navigator::pop_scope::PopEntryRegistry;
use crate::navigator::route::AnyResult;
use crate::navigator::{NavigatorHandle, ResultType, RouteId};

impl<R: Routable> RouterShared<R> {
    /// The places in the stack of the entries `route` stands for: its own,
    /// or those of the run its shell shows. `None` for a popup, and once the
    /// page has left.
    fn places_of(&self, route: RouteId) -> Option<std::ops::RangeInclusive<usize>> {
        let page_contents = *self.pages.borrow().get(&route)?;
        let stands_for = |entry: &RouterEntry<R>| page_contents.stands_for(entry);
        let stack = self.stack.borrow();
        let first = stack.iter().position(stands_for)?;
        let last = stack.iter().rposition(stands_for)?;
        Some(first..=last)
    }

    /// The bottom and the top entry `route` stands for, on the stack or, for
    /// a page `Branches` keeps in a branch it does not show, parked.
    pub(super) fn ends_of(&self, route: RouteId) -> Option<(RouterEntry<R>, RouterEntry<R>)> {
        let page_contents = *self.pages.borrow().get(&route)?;
        let ends = |entries: &[RouterEntry<R>]| {
            let mut held = entries
                .iter()
                .filter(|entry| page_contents.stands_for(entry));
            let bottom = held.next()?;
            Some((bottom.clone(), held.next_back().unwrap_or(bottom).clone()))
        };
        let (stack, parked) = (self.stack.borrow(), self.parked_entries.borrow());
        let mut branches = parked.iter().filter(|it| it.keeps(page_contents));
        ends(&stack).or_else(|| branches.find_map(|it| ends(&it.entries)))
    }

    /// Whether an entry lies below the topmost one that `page_contents` stands for,
    /// or would, for a parked one, once its branch is shown.
    fn has_below(&self, page_contents: PageContents) -> bool {
        let (stack, parked) = (self.stack.borrow(), self.parked_entries.borrow());
        if let Some(place) = stack.iter().rposition(|it| page_contents.stands_for(it)) {
            return place > 0;
        }
        let Some(mut branch) = parked.iter().find(|it| it.keeps(page_contents)) else {
            return false;
        };
        let mut below = branch
            .entries
            .iter()
            .rposition(|it| page_contents.stands_for(it));
        // The branch comes back where the branched run starts: on the stack, or
        // in a branch parked in its turn, of a run around it.
        while below == Some(0) {
            let run = PageContents::Shell(branch.branched);
            let starts =
                |entries: &[RouterEntry<R>]| entries.iter().position(|it| run.stands_for(it));
            below = starts(&stack);
            if below.is_some() {
                break;
            }
            let Some(outer) = parked.iter().find(|it| it.keeps(run)) else {
                break;
            };
            branch = outer;
            below = starts(&branch.entries);
        }
        below.is_some_and(|place| place > 0)
    }

    /// The navigators of the `Outlet`s inside `route` that show the topmost
    /// entry it stands for, innermost first; none for a page of an entry.
    fn outlets_inside(&self, route: RouteId) -> SmallVec<[NavigatorHandle; 3]> {
        let page_contents = self.pages.borrow().get(&route).copied();
        let Some(PageContents::Shell(run)) = page_contents else {
            return SmallVec::new();
        };
        let Some((_, top)) = self.ends_of(route) else {
            return SmallVec::new();
        };
        top.runs
            .iter()
            .rev()
            .take_while(|held| **held != run)
            .chain(std::iter::once(&run))
            .filter_map(|&run| self.outlet_of(run))
            .collect()
    }

    /// The pages inside `route`, innermost first, that a dismissal of it takes
    /// off: those the `Outlet`s of a shell show for its last entry, or for every
    /// entry an edit took off before it leaves.
    fn pages_inside(&self, route: RouteId) -> Vec<(NavigatorHandle, RouteId)> {
        if self.ends_of(route).is_none() {
            let left = self.left_inside.borrow();
            let inside = left.iter().find(|(shell, _)| *shell == route);
            let inside = inside.map_or(&[][..], |(_, inside)| inside);
            return inside.iter().filter_map(Inside::page).collect();
        }
        self.outlets_inside(route)
            .into_iter()
            .filter_map(|inner| {
                let page = inner.current().filter(|page| self.owns(*page))?;
                Some((inner, page))
            })
            .collect()
    }

    /// The popups that belong to the page `route`, bottom to top, with the outer navigator, which
    /// holds them: those over the page itself, and over the shell of a run whose last entry it
    /// shows (ADR-0443 §2).
    fn popups_of(&self, route: RouteId) -> Vec<(NavigatorHandle, RouteId)> {
        let outer = self.navigator().ok();
        let page = self.places_of(route).and_then(|places| {
            let stack = self.stack.borrow();
            let page_contents = stack.get(*places.end())?.page_at(0);
            let above = stack.get(places.end() + 1);
            let last = above.is_none_or(|above| above.page_at(0) != page_contents);
            let pages = self.pages.borrow();
            let page = pages
                .iter()
                .find(|(_, held)| last && **held == page_contents);
            page.map(|(&page, _)| page)
        });
        let Some((outer, page)) = outer.zip(page) else {
            return Vec::new();
        };
        let popups = self.popups_over(&outer, page).into_iter();
        popups.map(|popup| (outer.clone(), popup)).collect()
    }

    /// The popups on `navigator` over its page `route` and under the next one, bottom to top.
    pub(super) fn popups_over(&self, navigator: &NavigatorHandle, route: RouteId) -> Vec<RouteId> {
        let pages = self.pages.borrow();
        let routes = navigator.present_route_ids().into_iter();
        routes
            .skip_while(|id| *id != route)
            .skip(1)
            .take_while(|id| !pages.contains_key(id))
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
        // A page `Branches` shows in a slot above another leaves with the shell
        // of the slot and without those around it.
        let slot = self.depth_of_slot_below();
        let answer = self
            .placements_inside(slot.unwrap_or(0))
            .iter()
            .map(|inner| inner.ask_to_pop(request))
            .find(|answer| *answer != PopAnswer::Unhandled);
        let answer = match answer {
            Some(answer) => answer,
            None if slot.is_none() => outer.ask_to_pop(request),
            // What was asked may have navigated.
            None if self.top_key() == top => self.ask_slot(request),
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

    /// Resolve the actual `(NavigatorHandle, RouteId)` to remove when `route`
    /// on `navigator` is dismissed: if removing `route`'s entries empties one
    /// or more enclosing `#[nest]` runs placed as a `PageContents::Shell` page on an
    /// outer navigator, escalate to the outermost emptied shell page so no
    /// empty shell remains and `Outlet`'s `Addressing::is_last_page` does not
    /// falsely refuse removal when another entry exists outside the run.
    fn dismiss_target(
        &self,
        navigator: &NavigatorHandle,
        route: RouteId,
    ) -> (NavigatorHandle, RouteId) {
        let fallback = || (navigator.clone(), route);
        let Some(places) = self.places_of(route) else {
            return fallback();
        };
        let (first, last) = (*places.start(), *places.end());
        let escalated = {
            let stack = self.stack.borrow();
            let Some(entry) = stack.get(first) else {
                return fallback();
            };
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
            return fallback();
        };
        let host_nav = match host_level {
            None => self.navigator().ok(),
            Some(parent_run) => self.outlet_of(parent_run),
        };
        let shell_route = self
            .pages
            .borrow()
            .iter()
            .find_map(|(&id, &page_contents)| {
                (page_contents == PageContents::Shell(emptied_run)).then_some(id)
            });
        match (host_nav, shell_route) {
            (Some(nav), Some(shell)) => (nav, shell),
            _ => fallback(),
        }
    }
}

impl<R: Routable> PageStack for RouterShared<R> {
    fn owns(&self, route: RouteId) -> bool {
        self.pages.borrow().contains_key(&route)
    }

    fn can_pop(&self, route: RouteId) -> bool {
        let page_contents = self.pages.borrow().get(&route).copied();
        page_contents.is_some_and(|page_contents| self.has_below(page_contents))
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
        let entry = matches!(
            self.pages.borrow().get(&route),
            Some(PageContents::Entry(_))
        );
        entry
            && self
                .places_of(route)
                .is_some_and(|places| Some(*places.end()) == self.top_place())
    }

    fn is_kept_hidden(&self, route: RouteId) -> bool {
        let Some(page_contents) = self.pages.borrow().get(&route).copied() else {
            return false;
        };
        self.slot_is_hidden(page_contents)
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
        let (bottom, top) = self.ends_of(route)?;
        let route_val = std::rc::Rc::clone(&bottom.route);
        drop(super::router::RouterRetiredValues(vec![bottom, top]));
        let declared = route_val.result_type();
        drop(super::router::RouterRetiredValues(vec![route_val]));
        Some(declared)
    }

    fn claim_result(&self, route: RouteId) -> Option<Box<dyn AwaitedResult>> {
        let (bottom, top) = self.ends_of(route)?;
        let claimed = self.claim(bottom.key);
        drop(super::router::RouterRetiredValues(vec![bottom, top]));
        claimed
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
        let (check_navigator, check_route) = self.dismiss_target(navigator, route);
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
        // A last page stays, whatever its blocker would say: it is not asked.
        let blocked = !check_navigator.keeps_last_page(check_route)
            && self.blocks_navigator_pop_into(Some(check_route), &mut first);
        if blocked || first.is_held() {
            first.retire(result.take());
            first.resume();
            return Ok(false);
        }
        if !self.owns(route) {
            first.retire(result.take());
            first.resume();
            return Ok(false);
        }
        let (target_nav, target_route) = self.dismiss_target(navigator, route);
        let _suppress = self.suppress_nav_blockers();
        let _told = self.announce_on_exit();
        let inside = self.pages_inside(target_route);
        let over = self.popups_of(target_route);
        let removed = first
            .contain(|| target_nav.take_off(target_route, result.take()))
            .unwrap_or_default();
        if removed || !self.owns(target_route) {
            // They go with their page (ADR-0330 §2), the top one first.
            for (outer, popup) in over.into_iter().rev() {
                first.contain(|| outer.take_off(popup, None));
            }
            for (inner, page) in inside {
                first.contain(|| {
                    let _ = inner.take_off(page, None);
                });
                if self.owns(page) {
                    first.contain(|| self.forget(page));
                }
            }
        }
        first.resume();
        Ok(removed)
    }

    fn scopes_inside(&self, route: RouteId) -> Vec<PopEntryRegistry> {
        if self.ends_of(route).is_none() {
            let left = self.left_inside.borrow();
            let inside = left.iter().find(|(shell, _)| *shell == route);
            let inside = inside.map_or(&[][..], |(_, inside)| inside);
            return inside.iter().filter_map(Inside::scopes).collect();
        }
        let pages = self.pages_inside(route).into_iter();
        pages
            .filter_map(|(inner, page)| inner.route_scopes(page))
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
