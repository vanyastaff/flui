//! Asking a Router's guard about the entries already on its stack
//! ([`RouterHandle::recheck`](super::RouterHandle::recheck), ADR-0443 §5).

use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_view::navigation::RoutePath;

use super::guard::{NavigationCause, Redirects};
use super::handle::RouterError;
use super::placement::{PreparedPages, StartedRuns};
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared, stack_of};
use super::run::RunKey;
use crate::navigator::{NavigatorHandle, RouteId};

/// What a [`RouterHandle::recheck`](super::RouterHandle::recheck) did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// The guard admits every entry; none moved.
    Unchanged,
    /// The first entry the guard does not admit has left with those above it.
    /// It refused that entry, or where it redirects it is refused or loops, or
    /// a popup's code navigated as it was dismissed, which stands.
    Cut,
    /// They left, and the stack is what the guard redirected to.
    Redirected,
    /// The guard does not admit the bottom entry: the Router opened on its
    /// floor.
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
        self.forget_left();
        let entries = self.entries();
        let guard = self.guard();
        let stopped = guard.and_then(|guard| {
            let from = entries.0.last().map(|top| &*top.route);
            let routes = entries.0.iter().map(|entry| &*entry.route);
            self.decide(&guard, from, routes, NavigationCause::Recheck)
        });
        self.require_current(None)?;
        let Some(stopped) = stopped else {
            if entries.0.is_empty() {
                return self.open_floor(&navigator, &entries.0);
            }
            // A panic may have left other pages on the screen.
            self.end_cut_syncs();
            return Ok(Recheck::Unchanged);
        };
        if stopped.at == 0 {
            return self.open_floor(&navigator, &entries.0);
        }
        self.cut_to(stopped.at, &navigator, &entries.0)?;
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

    /// Take every one of `entries`, the stack, from `at` up off it.
    fn cut_to(
        &self,
        at: usize,
        navigator: &NavigatorHandle,
        entries: &[RouterEntry<R>],
    ) -> Result<(), RouterError> {
        let mut first = FirstPanic::new();
        let retired = self.take_off(at, navigator, entries, &mut first);
        let synced = first.contain(|| self.sync(&mut PreparedPages::default()));
        first.retire(retired);
        first.resume();
        synced.unwrap_or(Ok(()))
    }

    /// Open on the floor in place of `entries`, the stack, as far as the guard
    /// admits it, or on the blank page.
    fn open_floor(
        &self,
        navigator: &NavigatorHandle,
        entries: &[RouterEntry<R>],
    ) -> Result<Recheck, RouterError> {
        let mut first = FirstPanic::new();
        let retired = self.take_off(0, navigator, entries, &mut first);
        // A popup's code may have navigated: what the guard admitted then
        // stands.
        let navigated = !self.stack.borrow().is_empty();
        let opened = if navigated {
            None
        } else {
            first.contain(|| {
                let floor =
                    self.admit_opening(stack_of(&**self.floor), NavigationCause::Floor, Vec::new);
                let floor = RouterRetiredValues(floor.into_iter().map(Rc::new).collect());
                self.require_current(None)?;
                if floor.0.is_empty() {
                    return Ok(Recheck::Vacant);
                }
                self.apply_over(RouterRetiredValues(Vec::new()), floor, &[], None)?;
                Ok(Recheck::Floor)
            })
        };
        // Whatever stands is shown, the blank page over an empty stack.
        if !matches!(opened, Some(Ok(Recheck::Floor) | Err(_))) {
            first.contain(|| self.sync(&mut PreparedPages::default()));
        }
        first.retire(retired);
        first.resume();
        opened.unwrap_or(Ok(Recheck::Cut))
    }

    /// Commit the stack without those of `entries` from `at` up, or without
    /// more when the guard popped some below as it ran, and dismiss the popups
    /// above their pages. The navigators are behind until a sync. What it
    /// retires is for the caller to drop after that: it runs user code.
    fn take_off(
        &self,
        at: usize,
        navigator: &NavigatorHandle,
        entries: &[RouterEntry<R>],
        first: &mut FirstPanic,
    ) -> impl Sized + use<R> {
        let next: Vec<_> = {
            let stack = self.stack.borrow();
            let pairs = stack.iter().zip(&entries[..at]);
            pairs
                .take_while(|(entry, kept)| entry.key == kept.key)
                .map(|(entry, _)| entry.clone())
                .collect()
        };
        let retired = self.commit(next, StartedRuns::new());
        self.fall_behind();
        self.dismiss_each(navigator, first);
        let mut levels: Vec<RunKey> = Vec::new();
        for run in entries[at..].iter().flat_map(|entry| &entry.runs) {
            if !levels.contains(run) {
                levels.push(*run);
            }
        }
        for run in levels {
            if let Some(navigator) = self.outlet_of(run) {
                self.dismiss_each(&navigator, first);
            }
        }
        retired
    }

    /// Dismiss each popup above the top page of `navigator`, outermost first.
    /// One whose code panics or pushes a page over the next does not keep that
    /// one.
    fn dismiss_each(&self, navigator: &NavigatorHandle, first: &mut FirstPanic) {
        let popups: Vec<RouteId> = {
            let pages = self.pages.borrow();
            let shown = navigator.present_route_ids().into_iter().rev();
            shown.take_while(|id| !pages.contains_key(id)).collect()
        };
        for popup in popups {
            if navigator.current() == Some(popup) {
                first.contain(|| navigator.pop_until(|id| id != popup));
            }
            if navigator.present_route_ids().contains(&popup) {
                first.contain(|| navigator.remove_route(popup));
            }
        }
    }
}
