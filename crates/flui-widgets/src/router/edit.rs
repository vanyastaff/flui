//! The edits of a Router's one stack (ADR-0443 §2): what a
//! [`RouterHandle`](super::RouterHandle) of any level and the presentation's
//! navigation intents end in. An edit made [`Within`] a run moves that run's
//! entries and no other.

use std::rc::Rc;

use flui_foundation::MutatedDuringBuild;
use flui_view::navigation::{RouteParseError, RoutePath};
use smallvec::smallvec;

use super::handle::RouterError;
use super::placement::StartedRuns;
use super::routable::Routable;
use super::router::{Editing, RouterEntry, RouterRetiredValues, RouterShared};
use super::run::{PushedPage, RunKey, RunPath, ShellRoute, Shown};
use crate::navigator::NavigatorHandle;

/// The run a nested handle's edit is made in, with the route its shell is
/// built from.
pub(super) struct Within<'a, R> {
    pub(super) run: RunKey,
    pub(super) shell: &'a Rc<ShellRoute<R>>,
}

impl<R> Clone for Within<'_, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R> Copy for Within<'_, R> {}

impl<R: Routable> RouterShared<R> {
    /// Whether an edit may run now: the router is mounted and its UI runtime
    /// is not building (ADR-0330 §3). A refusal from `build` is reported on
    /// the `flui.signals` target. The edit counts as running while the
    /// returned guard lives.
    pub(super) fn editable(&self) -> Result<Editing<'_>, RouterError> {
        self.require_mounted()?;
        let building = self.build_phase.is_building();
        MutatedDuringBuild::check(building, "Router").map_err(|_| RouterError::DuringBuild)?;
        Ok(Editing::begin(&self.editing))
    }

    fn require_mounted(&self) -> Result<(), RouterError> {
        if self.mounted.get() {
            Ok(())
        } else {
            Err(RouterError::Disposed)
        }
    }

    /// Whether an edit made `within` a run may move an entry: the router is
    /// mounted and the run holds the top entry. Read again after each point
    /// that ran user code, which may have navigated.
    pub(super) fn require_current(&self, within: Option<Within<'_, R>>) -> Result<(), RouterError> {
        self.require_mounted()?;
        let Some(Within { run, .. }) = within else {
            return Ok(());
        };
        if self.tops(run) {
            return Ok(());
        }
        let on_stack = self
            .stack
            .borrow()
            .iter()
            .any(|entry| entry.runs.first() == Some(&run));
        Err(if on_stack {
            RouterError::NotCurrent
        } else {
            RouterError::Disposed
        })
    }

    /// Pop the popups above the top page of `navigator`: they belong to it
    /// (ADR-0330 §2).
    fn dismiss_popups(&self, navigator: &NavigatorHandle) {
        navigator.pop_until(|id| self.pages.borrow().contains_key(&id));
    }

    /// Whether a popup is above the top page of `navigator`.
    fn popup_on_top(&self, navigator: &NavigatorHandle) -> bool {
        navigator
            .current()
            .is_some_and(|id| !self.pages.borrow().contains_key(&id))
    }

    /// Push `route`, placing its page through `pushed`: on the outer
    /// navigator, or on the `Outlet`'s when the value continues the top run,
    /// which it does when the edit is made `within` that run.
    pub(super) fn push(
        &self,
        route: R,
        within: Option<Within<'_, R>>,
        pushed: &mut dyn PushedPage,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.require_current(within)?;
        let mut started = StartedRuns::new();
        let mut entry = RouterEntry {
            key: self.keys.entry(),
            route: Rc::new(route),
            runs: RunPath::new(),
        };
        let mut dismissed = false;
        let mut given_back = 0;
        loop {
            // A value whose own code moves the stack each time its page is
            // built starts a run of its own rather than being placed for
            // ever.
            let below = if within.is_some() || given_back < 2 {
                self.top_entry()
            } else {
                None
            };
            started.clear();
            entry.runs = if let Some(Within { run, .. }) = within {
                smallvec![run]
            } else {
                self.runs_for(&entry.route, below.as_ref(), &mut started)
            };
            let continued = below
                .as_ref()
                .and_then(|below| below.runs.first().copied())
                .filter(|run| entry.runs.first() == Some(run));
            // A value that continues the top run is a page of the run's
            // `Outlet`; the shell stays (ADR-0443 §2).
            let Some(run) = continued else {
                break;
            };
            // That page goes under every popup of the Router's: those go
            // first, as `replace` dismisses them. Their observers may
            // navigate, so the top is read again.
            if !dismissed && self.popup_on_top(&navigator) {
                dismissed = true;
                drop(below);
                self.dismiss_popups(&navigator);
                self.require_current(within)?;
                continue;
            }
            entry = match self.push_into_run(run, entry, pushed) {
                Ok(()) => return Ok(()),
                Err(entry) => entry,
            };
            // Given back: the run left, or was covered, while the value's own
            // code ran. An edit within the run is then refused; the outer
            // Router's is placed over what the stack holds now.
            self.require_current(within)?;
            given_back += 1;
        }
        let shown = entry
            .runs
            .first()
            .map_or(Shown::Entry(entry.key), |&run| Shown::Shell(run));
        let page = self.outer_page(shown, &entry.route);
        let mut entry = Some(entry);
        pushed.push(&navigator, page, &mut |id| {
            self.pages.borrow_mut().insert(id, shown);
            self.stack.borrow_mut().extend(entry.take());
            self.runs.borrow_mut().extend(started.drain(..));
        });
        Ok(())
    }

    /// Replace the top entry with one for `route`. The value continues the
    /// run of the entry below it, or stays in the run the edit is made
    /// `within`.
    pub(super) fn replace(
        &self,
        route: R,
        within: Option<Within<'_, R>>,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.require_current(within)?;
        self.dismiss_popups(&navigator);
        self.require_current(within)?;
        let entries = self.entries();
        let mut started = StartedRuns::new();
        let runs = if let Some(Within { run, .. }) = within {
            smallvec![run]
        } else {
            let below = entries
                .0
                .len()
                .checked_sub(2)
                .map(|index| &entries.0[index]);
            self.runs_for(&route, below, &mut started)
        };
        let entry = RouterEntry {
            key: self.keys.entry(),
            route: Rc::new(route),
            runs,
        };
        let mut next = RouterRetiredValues(entries.0.clone());
        next.0.pop();
        next.0.push(entry);
        self.apply(next, started, within)
    }

    /// Pop with `pop` on the navigator that shows the top: a popup above
    /// the outer navigator's top page, else the `Outlet` that shows the top
    /// entry while a popup is above its top page or its run holds another
    /// page, else the outer navigator's top page, unless it is the last.
    pub(super) fn pop_top(
        &self,
        within: Option<Within<'_, R>>,
        pop: &mut dyn FnMut(&NavigatorHandle) -> bool,
    ) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        self.require_current(within)?;
        if self.popup_on_top(&navigator) {
            return Ok(pop(&navigator));
        }
        let inner = self.inner_pop_target();
        // It may have ended a sync a panic cut short, which builds pages.
        self.require_current(within)?;
        if let Some(inner) = inner {
            return Ok(pop(&inner));
        }
        if self.stack.borrow().len() <= 1 {
            return Ok(false);
        }
        if let Some(retired) = self.take_unplaced_top() {
            let _told = self.announce_on_exit();
            drop(retired);
            return Ok(true);
        }
        Ok(pop(&navigator))
    }

    /// Navigate to `path`, whose stack [`Routable::back_stack`] derives: how
    /// the outer handle and an inbound URL reach the router.
    pub(super) fn go_path(&self, path: &RoutePath) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let target = RouterRetiredValues(R::back_stack(path)?);
        self.go_to(target, path, None)
    }

    /// Reconcile the stack, or the part of it the edit is made `within`, to
    /// `target`, which `path` derived.
    pub(super) fn go_to(
        &self,
        mut target: RouterRetiredValues<R>,
        path: &RoutePath,
        within: Option<Within<'_, R>>,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let _told = self.announce_on_exit();
        let navigator = self.navigator()?;
        if target.0.is_empty() {
            return Err(RouterError::Parse(RouteParseError::NoMatch {
                path: path.clone(),
            }));
        }
        self.require_current(within)?;
        // How many entries of the stack stay, and whether they are the whole
        // stack. The routes' `==` runs on a snapshot, outside the stack's
        // borrow, and may navigate: only the matching entries still in place
        // are kept.
        let kept = || {
            let entries = self.entries();
            // The entries below the run stay as they are.
            let base = within.map_or(0, |Within { run, .. }| {
                entries
                    .0
                    .iter()
                    .take_while(|entry| entry.runs.first() != Some(&run))
                    .count()
            });
            let equal = entries.0[base..]
                .iter()
                .zip(&target.0)
                .take_while(|(entry, target)| *entry.route == **target)
                .count();
            let stack = self.stack.borrow();
            let kept = stack
                .iter()
                .zip(&entries.0[..base + equal])
                .take_while(|(entry, kept)| entry.key == kept.key)
                .count();
            (kept, kept.saturating_sub(base), stack.len())
        };
        let mut prefix = kept();
        // An edit that moves an entry dismisses the popups first, whichever
        // navigator the entry is on.
        if prefix.1 != target.0.len() || prefix.0 != prefix.2 {
            self.require_current(within)?;
            self.dismiss_popups(&navigator);
            self.require_current(within)?;
            // Popup observers may have navigated again. No cached index or
            // kept-entry identity survives that user-effect boundary.
            prefix = kept();
        }
        let (kept, matched, current) = prefix;
        self.require_current(within)?;
        if matched == target.0.len() && kept == current {
            return Ok(());
        }
        let mut next = RouterRetiredValues(self.stack.borrow()[..kept].to_vec());
        // The admitted values move into entries one at a time, the rest
        // staying in a guard, so an unwind retires them instead of dropping
        // them.
        let mut added = RouterRetiredValues(target.0.split_off(matched));
        added.0.reverse();
        let mut started = StartedRuns::new();
        while let Some(route) = added.0.pop() {
            let runs = match within {
                Some(Within { run, .. }) => smallvec![run],
                None => self.runs_for(&route, next.0.last(), &mut started),
            };
            next.0.push(RouterEntry {
                key: self.keys.entry(),
                route: Rc::new(route),
                runs,
            });
        }
        self.apply(next, started, within)
    }

    /// Make `next` the stack. Every page is built before the commit: user
    /// code that panics while one is built leaves the stack and the
    /// navigators as they were.
    fn apply(
        &self,
        mut next: RouterRetiredValues<RouterEntry<R>>,
        started: StartedRuns<R>,
        within: Option<Within<'_, R>>,
    ) -> Result<(), RouterError> {
        let mut prepared = self.prepare(&next.0);
        // The routes' code ran: a run it covered or dropped takes no edit.
        self.require_current(within)?;
        let retired = self.commit(std::mem::take(&mut next.0), started);
        let replaced = within.and_then(|within| self.follow_bottom(within));
        let synced = self.sync(&mut prepared);
        drop(prepared);
        // Before `retired`, which then drops the last hold on each route that
        // left, one contained after another.
        drop(replaced);
        drop(retired);
        synced
    }

    /// Build the shell of the run edited `within` from its bottom entry, on
    /// a page that keeps its state, when the edit replaced that entry. The
    /// shell is the one whose `Outlet` shows the run, which another handle's
    /// may not be: a route's code can drop a run an edit then brings back
    /// under a new shell.
    fn follow_bottom(&self, within: Within<'_, R>) -> Option<Rc<R>> {
        let bottom = self
            .stack
            .borrow()
            .iter()
            .find(|entry| entry.runs.first() == Some(&within.run))
            .map(|entry| Rc::clone(&entry.route))?;
        let shell = self
            .runs
            .borrow()
            .get(&within.run)
            .and_then(|record| record.shell.clone())
            .unwrap_or_else(|| Rc::clone(within.shell));
        if Rc::ptr_eq(&bottom, &shell.route()) {
            return None;
        }
        let replaced = shell.set(bottom);
        if let Ok(outer) = self.navigator() {
            outer.rebuild_pages();
        }
        Some(replaced)
    }
}
