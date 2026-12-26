//! Asking a Router's guard about the entries already on its stack
//! ([`RouterHandle::recheck`](super::RouterHandle::recheck), ADR-0443 §5).

use std::rc::Rc;

use flui_view::navigation::RoutePath;

use super::guard::{NavigationCause, Redirects};
use super::handle::RouterError;
use super::placement::{PreparedPages, StartedRuns};
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared, blank_route, stack_of};
use super::run::Shown;
use crate::navigator::NavigatorHandle;

/// What a [`RouterHandle::recheck`](super::RouterHandle::recheck) did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// The guard admits every entry; none moved.
    Unchanged,
    /// The first entry the guard does not admit has left with those above it.
    /// It refused that entry, or where it redirects it is refused or loops.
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
    /// does not admit off the stack with those above it. That is committed
    /// before any other user code runs, a popup's or the floor's included:
    /// whatever fails or navigates after it, they have left.
    pub(super) fn recheck(&self) -> Result<Recheck, RouterError> {
        let _editing = self.editable()?;
        let _told = self.announce_on_exit();
        let navigator = self.navigator()?;
        let entries = self.entries();
        let guard = self.guard();
        let stopped = guard.and_then(|guard| {
            let from = entries.0.last().map(|top| &*top.route);
            let routes = entries.0.iter().map(|entry| &*entry.route);
            self.decide(&guard, from, routes, NavigationCause::Recheck)
        });
        self.require_current(None)?;
        let stopped = match stopped {
            Some(stopped) if stopped.at > 0 => stopped,
            None if !entries.0.is_empty() => {
                // A panic may have left other pages on the screen.
                self.end_cut_syncs();
                return Ok(Recheck::Unchanged);
            }
            _ => {
                self.vacate(&navigator);
                return self.open_floor();
            }
        };
        self.cut_to(&entries.0[..stopped.at], &navigator)?;
        let Some(to) = stopped.redirect else {
            return Ok(Recheck::Cut);
        };
        let at = entries.0[stopped.at].route.to_path();
        match self.go_on(at.clone(), &to) {
            Ok(()) => return Ok(Recheck::Redirected),
            Err(RouterError::Disposed) => return Err(RouterError::Disposed),
            Err(RouterError::RedirectLoop { chain }) => tracing::warn!(
                chain = ?chain.iter().map(RoutePath::as_str).collect::<Vec<_>>(),
                "a Router's guard redirects an entry of its stack in a loop; the entry has left"
            ),
            Err(refused) => {
                tracing::debug!(at = at.as_str(), %refused, "an entry of a Router has left");
            }
        }
        Ok(Recheck::Cut)
    }

    /// Go where the guard redirects the entry at `from`, which has left.
    fn go_on(&self, from: RoutePath, to: &R) -> Result<(), RouterError> {
        let mut redirects = Redirects::default();
        let path = to.to_path();
        redirects.follow(|| from, path.clone())?;
        let target = RouterRetiredValues(stack_of(to).into_iter().map(Rc::new).collect());
        self.go_to(target, &path, None, NavigationCause::Recheck, redirects)
    }

    /// Take every entry above `kept`, the bottom of the stack, off it: fewer
    /// stay when the guard popped one of those as it ran.
    fn cut_to(
        &self,
        kept: &[RouterEntry<R>],
        navigator: &NavigatorHandle,
    ) -> Result<(), RouterError> {
        let runs = self.top_entry().map_or_default(|top| top.runs);
        let next: Vec<_> = {
            let stack = self.stack.borrow();
            let pairs = stack.iter().zip(kept);
            pairs
                .take_while(|(entry, kept)| entry.key == kept.key)
                .map(|(entry, _)| entry.clone())
                .collect()
        };
        let retired = self.commit(next, StartedRuns::new());
        self.fall_behind();
        self.dismiss_above(navigator, &runs);
        let synced = self.sync(&mut PreparedPages::default());
        drop(retired);
        synced
    }

    /// Empty the stack, and show the blank page.
    fn vacate(&self, navigator: &NavigatorHandle) {
        if self.stack.borrow().is_empty() && self.blank_page().is_some() {
            return;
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
    }

    /// Open on the floor in place of the blank page, as far as the guard
    /// admits it.
    fn open_floor(&self) -> Result<Recheck, RouterError> {
        let floor = self.admit_opening(stack_of(&**self.floor), NavigationCause::Floor, Vec::new);
        let floor = RouterRetiredValues(floor.into_iter().map(Rc::new).collect());
        self.require_current(None)?;
        if floor.0.is_empty() {
            return Ok(Recheck::Vacant);
        }
        self.apply_over(RouterRetiredValues(Vec::new()), floor, &[], None)?;
        Ok(Recheck::Floor)
    }
}
