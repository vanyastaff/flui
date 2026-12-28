//! Asking a Router's guard about the entries already on its stack
//! ([`RouterHandle::recheck`](super::RouterHandle::recheck), ADR-0443 §5).

use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_view::navigation::RoutePath;

use super::edit::Leaving;
use super::guard::{NavigationCause, Redirects};
use super::handle::RouterError;
use super::opening::unrestored;
use super::placement::{PreparedPages, StartedRuns};
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared, stack_of};
use super::run::RunKey;
use crate::navigator::{NavigatorHandle, RouteId};

/// What a [`RouterHandle::recheck`](super::RouterHandle::recheck) did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// The guard admits every entry, those of the branches not shown included;
    /// none moved.
    Unchanged,
    /// The first entry the guard does not admit has left with those above it.
    /// It refused that entry, or where it redirects it is refused or loops, or
    /// a popup's code navigated as it was dismissed, which stands.
    /// Or it refused or redirected an entry of a branch the stack does not show,
    /// which has left that branch with those above it.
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
    /// Ask the guard about every entry of the stack, then about those of each
    /// parked branch. See [`RouterHandle::recheck`](super::RouterHandle::recheck).
    pub(super) fn recheck(&self) -> Result<Recheck, RouterError> {
        let _editing = self.editable()?;
        let _told = self.announce_on_exit();
        let did = self.recheck_stack()?;
        let cut = self.recheck_parked()?;
        if cut {
            self.end_cut_syncs();
        }
        Ok(if cut && did == Recheck::Unchanged {
            Recheck::Cut
        } else {
            did
        })
    }

    /// Ask the guard about every entry, bottom to top, and take the first it
    /// does not admit off the stack with those above it. That is committed
    /// before any other user code runs, a popup's or the floor's included:
    /// whatever fails or navigates after it, they have left.
    fn recheck_stack(&self) -> Result<Recheck, RouterError> {
        let navigator = self.navigator()?;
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

    /// Ask the guard about the entries of each parked branch, an outer one
    /// before those inside it, and take the first it does not admit out of it
    /// with those above. Whether one was. Each cut is committed before the
    /// next question, so a guard that panics keeps those made.
    fn recheck_parked(&self) -> Result<bool, RouterError> {
        let mut cut = false;
        let mut asked: Vec<(RunKey, usize)> = Vec::new();
        while let Some(guard) = self.guard() {
            let next = {
                let parked = self.parked.borrow();
                let next = parked.iter().find(|it| {
                    let inside_unasked = parked.iter().any(|outer| {
                        outer.holds(it.branched) && !asked.contains(&(outer.branched, outer.branch))
                    });
                    !inside_unasked && !asked.contains(&(it.branched, it.branch))
                });
                next.map(|it| {
                    let entries = RouterRetiredValues(it.entries.clone());
                    ((it.branched, it.branch), entries)
                })
            };
            let Some((place, entries)) = next else {
                break;
            };
            asked.push(place);
            let from = self.top_entry().map(|top| top.route);
            let routes = entries.0.iter().map(|entry| &*entry.route);
            let stopped = self.decide(&guard, from.as_deref(), routes, NavigationCause::Recheck);
            self.require_current(None)?;
            let Some(stopped) = stopped else {
                continue;
            };
            cut = true;
            let left = {
                let left = &entries.0[stopped.at..];
                let mut parked = self.parked.borrow_mut();
                for it in parked.iter_mut() {
                    it.entries
                        .retain(|entry| !left.iter().any(|left| left.key == entry.key));
                }
                parked.retain(|it| !it.entries.is_empty());
                drop(parked);
                self.prune()
            };
            // The `Outlet`s that `Branches` keeps mounted follow, also when a
            // later question panics.
            self.fall_behind();
            drop(left);
        }
        Ok(cut)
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
                let floor = unrestored(stack_of(&**self.floor));
                let floor = self.admit_opening(floor, NavigationCause::Floor, Vec::new);
                let floor = floor.into_iter().map(|opening| Rc::new(opening.route));
                let floor = RouterRetiredValues(floor.collect());
                self.require_current(None)?;
                if floor.0.is_empty() {
                    return Ok(Recheck::Vacant);
                }
                self.apply_over(
                    RouterRetiredValues(Vec::new()),
                    floor,
                    &[],
                    None,
                    Leaving::none(),
                    None,
                )?;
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
        self.dismiss_those(navigator, &self.popups_on(navigator), first);
    }

    /// The popups above the top page of `navigator`, outermost first.
    pub(super) fn popups_on(&self, navigator: &NavigatorHandle) -> Vec<RouteId> {
        let pages = self.pages.borrow();
        let shown = navigator.present_route_ids().into_iter().rev();
        shown.take_while(|id| !pages.contains_key(id)).collect()
    }

    /// Dismiss each of `popups` that `navigator` still shows.
    pub(super) fn dismiss_those(
        &self,
        navigator: &NavigatorHandle,
        popups: &[RouteId],
        first: &mut FirstPanic,
    ) {
        for &popup in popups {
            if navigator.current() == Some(popup) {
                first.contain(|| navigator.pop_until(|id| id != popup));
            }
            if navigator.present_route_ids().contains(&popup) {
                first.contain(|| navigator.remove_route(popup));
            }
        }
    }
}
