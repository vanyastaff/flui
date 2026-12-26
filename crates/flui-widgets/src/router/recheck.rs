//! Asking a Router's guard about the entries already on its stack
//! ([`RouterHandle::recheck`](super::RouterHandle::recheck), ADR-0443 §5).

use std::rc::Rc;

use super::guard::{NavigationCause, Redirects};
use super::handle::RouterError;
use super::placement::StartedRuns;
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared, blank_route, stack_of};
use super::run::Shown;

/// What a [`RouterHandle::recheck`](super::RouterHandle::recheck) did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// The guard admits every entry; none moved.
    Unchanged,
    /// The first entry the guard does not admit has left with those above it.
    /// It refused that entry, or a page it redirects to.
    Cut,
    /// They left, and the stack is what the guard redirected to.
    Redirected,
    /// The guard does not admit the bottom entry: the Router opened on its
    /// floor, as it does when it mounts.
    Floor,
    /// Nor does it admit the floor: the stack is empty, over a blank page,
    /// until a navigation is admitted.
    Vacant,
}

impl<R: Routable> RouterShared<R> {
    /// Ask the guard about every entry, bottom to top, and take the first it
    /// does not admit off the stack with those above it, before anything it
    /// redirects to is asked about: whatever that comes to, they have left.
    pub(super) fn recheck(&self) -> Result<Recheck, RouterError> {
        let _editing = self.editable()?;
        let _told = self.announce_on_exit();
        let navigator = self.navigator()?;
        let guard = self.guard();
        let from = self.top_entry().map(|top| top.route);
        let mut dismissed = false;
        let (mut kept, stopped) = loop {
            let entries = self.entries();
            let stopped = guard.as_ref().and_then(|guard| {
                let routes = entries.0.iter().map(|entry| &*entry.route);
                self.decide(guard, from.as_deref(), routes, NavigationCause::Recheck)
            });
            if stopped.is_none() && !entries.0.is_empty() {
                return Ok(Recheck::Unchanged);
            }
            // As an edit does, with observers that may navigate: the stack
            // they leave is asked about once more.
            if !dismissed {
                dismissed = true;
                self.dismiss_above_top(&navigator);
            }
            self.require_current(None)?;
            if self.holds(&entries.0) {
                break (entries, stopped);
            }
        };
        let Some(stopped) = stopped.filter(|stopped| stopped.at > 0) else {
            return self.open_floor();
        };
        let mut left = RouterRetiredValues(kept.0.split_off(stopped.at));
        let at = left.0.swap_remove(0).route;
        self.apply(kept, StartedRuns::new(), None)?;
        let Some(to) = stopped.redirect else {
            return Ok(Recheck::Cut);
        };
        let mut redirects = Redirects::default();
        let path = to.to_path();
        let went = redirects
            .follow(|| at.to_path(), path.clone())
            .and_then(|()| {
                let target = stack_of(&to).into_iter().map(Rc::new).collect();
                let target = RouterRetiredValues(target);
                self.go_to(target, &path, None, NavigationCause::Recheck, redirects)
            });
        match went {
            Ok(()) => return Ok(Recheck::Redirected),
            Err(RouterError::RedirectLoop { chain }) => tracing::warn!(
                ?chain,
                "a Router's guard redirects an entry of its stack in a loop; the entry has left"
            ),
            Err(refused) => {
                let at = at.to_path();
                tracing::debug!(at = at.as_str(), %refused, "an entry of a Router has left");
            }
        }
        Ok(Recheck::Cut)
    }

    /// Whether `entries` are the stack.
    fn holds(&self, entries: &[RouterEntry<R>]) -> bool {
        let stack = self.stack.borrow();
        stack
            .iter()
            .map(|entry| entry.key)
            .eq(entries.iter().map(|entry| entry.key))
    }

    /// Open on the floor in place of the whole stack, as far as the guard
    /// admits it.
    fn open_floor(&self) -> Result<Recheck, RouterError> {
        let floor = self.admit_opening(stack_of(&**self.floor), NavigationCause::Floor, Vec::new);
        if floor.is_empty() {
            self.vacate()?;
            return Ok(Recheck::Vacant);
        }
        let floor = RouterRetiredValues(floor.into_iter().map(Rc::new).collect());
        self.apply_over(RouterRetiredValues(Vec::new()), floor, &[], None)?;
        Ok(Recheck::Floor)
    }

    /// Empty the stack, and show the blank page.
    fn vacate(&self) -> Result<(), RouterError> {
        let navigator = self.navigator()?;
        self.require_current(None)?;
        if self.blank_page().is_some() {
            return Ok(());
        }
        let leaving = navigator.present_route_ids();
        let retired = self.commit(Vec::new(), StartedRuns::new());
        navigator.replace_tail(None, Vec::new(), blank_route(), |ids| {
            let mut pages = self.pages.borrow_mut();
            for id in &leaving {
                pages.remove(id);
            }
            pages.extend(ids.into_iter().map(|id| (id, Shown::Blank)));
        });
        drop(retired);
        Ok(())
    }
}
