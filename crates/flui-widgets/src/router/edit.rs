//! The edits of a Router's one stack (ADR-0443 §2): what a
//! [`RouterHandle`](super::RouterHandle) of any level and the presentation's
//! navigation intents end in. An edit made `within` a run moves that run's
//! entries and no other.

use std::rc::Rc;

use flui_foundation::MutatedDuringBuild;
use flui_view::navigation::{RouteParseError, RoutePath};
use smallvec::SmallVec;

use super::handle::RouterError;
use super::placement::{PopTarget, StartedRuns};
use super::routable::Routable;
use super::router::{Editing, RouterEntry, RouterRetiredValues, RouterShared};
use super::run::{PushedPage, RunKey, RunPath};
use crate::navigator::NavigatorHandle;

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
    pub(super) fn require_current(&self, within: Option<RunKey>) -> Result<(), RouterError> {
        self.require_mounted()?;
        let Some(run) = within else {
            return Ok(());
        };
        if self.tops(run) {
            return Ok(());
        }
        let on_stack = self
            .stack
            .borrow()
            .iter()
            .any(|entry| entry.runs.contains(&run));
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
    pub(super) fn popup_on_top(&self, navigator: &NavigatorHandle) -> bool {
        navigator
            .current()
            .is_some_and(|id| !self.pages.borrow().contains_key(&id))
    }

    /// Push `route`, placing its page through `pushed`: on the outer
    /// navigator, or on the `Outlet`'s when the value continues the top run,
    /// which it does when the edit is made `within` that run.
    pub(super) fn push(
        &self,
        route: Rc<R>,
        within: Option<RunKey>,
        pushed: &mut dyn PushedPage,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.require_current(within)?;
        let mut started = StartedRuns::new();
        let mut entry = RouterEntry {
            key: self.keys.entry(),
            route,
            runs: RunPath::new(),
        };
        let mut dismissed = false;
        let mut given_back = 0;
        loop {
            started.clear();
            let top = self.top_entry();
            let held = held_within(top.as_ref(), within);
            // A value whose own code moves the stack each time its page is
            // built starts a run of its own rather than being placed for
            // ever.
            let below = if within.is_some() || given_back < 2 {
                top
            } else {
                None
            };
            entry.runs = self.runs_for(&entry.route, below.as_ref(), &held, &mut started);
            let shared = below.as_ref().map_or(0, |below| entry.shared_depth(below));
            // A value that continues a run is a page of the `Outlet` of the
            // innermost run it continues: its own, or the shell of a run that
            // starts there. The shells above stay (ADR-0443 §2).
            let Some(&run) = shared.checked_sub(1).and_then(|last| entry.runs.get(last)) else {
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
            entry = match self.push_into_run(run, entry, &mut started, pushed) {
                Ok(()) => return Ok(()),
                Err(entry) => entry,
            };
            // Given back: the run left, or was covered, while the value's own
            // code ran. An edit within the run is then refused; the outer
            // Router's is placed over what the stack holds now.
            self.require_current(within)?;
            given_back += 1;
        }
        let shown = entry.page_at(0);
        let page = self.level_page(None, shown, &entry.route);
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
    pub(super) fn replace(&self, route: Rc<R>, within: Option<RunKey>) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.require_current(within)?;
        self.dismiss_popups(&navigator);
        self.require_current(within)?;
        let entries = self.entries();
        let mut started = StartedRuns::new();
        let held = held_within(entries.0.last(), within);
        let below = entries.0.iter().rev().nth(1);
        let runs = self.runs_for(&route, below, &held, &mut started);
        let entry = RouterEntry {
            key: self.keys.entry(),
            route,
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
        within: Option<RunKey>,
        pop: &mut dyn FnMut(&NavigatorHandle) -> bool,
    ) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        self.require_current(within)?;
        // It may end a sync a panic cut short, which builds pages.
        self.catch_up_top();
        self.require_current(within)?;
        if self.popup_on_top(&navigator) {
            return Ok(pop(&navigator));
        }
        match self.pop_target() {
            PopTarget::Inner(inner) => Ok(pop(&inner)),
            PopTarget::Unplaced => {
                // Told also when a result the entry held ends in a panic.
                let _told = self.announce_on_exit();
                Ok(self.take_unplaced_top().is_some())
            }
            PopTarget::Outer if self.stack.borrow().len() <= 1 => Ok(false),
            PopTarget::Outer => {
                let _told = self.announce_on_exit();
                Ok(pop(&navigator))
            }
        }
    }

    /// Navigate to `path`, whose stack [`Routable::back_stack`] derives: how
    /// the outer handle and an inbound URL reach the router.
    pub(super) fn go_path(&self, path: &RoutePath) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let target = R::back_stack(path)?.into_iter().map(Rc::new).collect();
        let target = RouterRetiredValues(target);
        self.go_to(target, path, None)
    }

    /// Reconcile the stack, or the part of it the edit is made `within`, to
    /// `target`, which `path` derived.
    pub(super) fn go_to(
        &self,
        mut target: RouterRetiredValues<Rc<R>>,
        path: &RoutePath,
        within: Option<RunKey>,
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
            let base = within.map_or(0, |run| {
                entries
                    .0
                    .iter()
                    .take_while(|entry| !entry.runs.contains(&run))
                    .count()
            });
            let equal = entries.0[base..]
                .iter()
                .zip(&target.0)
                .take_while(|(entry, target)| *entry.route == ***target)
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
        let held = held_within(self.top_entry().as_ref(), within);
        let mut next = RouterRetiredValues(self.stack.borrow()[..kept].to_vec());
        // The admitted values move into entries one at a time, the rest
        // staying in a guard, so an unwind retires them instead of dropping
        // them.
        let mut added = RouterRetiredValues(target.0.split_off(matched));
        added.0.reverse();
        let mut started = StartedRuns::new();
        while let Some(route) = added.0.pop() {
            let runs = self.runs_for(&route, next.0.last(), &held, &mut started);
            next.0.push(RouterEntry {
                key: self.keys.entry(),
                route,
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
        started: StartedRuns,
        within: Option<RunKey>,
    ) -> Result<(), RouterError> {
        let mut prepared = self.prepare(&next.0);
        // The routes' code ran: a run it covered or dropped takes no edit.
        self.require_current(within)?;
        let reshelled = self.reshelled(&next.0);
        let retired = self.commit(std::mem::take(&mut next.0), started);
        for level in reshelled {
            let shows = level.map_or_else(|| self.navigator().ok(), |run| self.outlet_of(run));
            if let Some(navigator) = shows {
                navigator.rebuild_pages();
            }
        }
        let synced = self.sync(&mut prepared);
        drop(prepared);
        drop(retired);
        synced
    }

    /// The levels that show a shell of a run the stack and `next` both hold
    /// and whose bottom entry is another in `next`: the shell stays and is
    /// built again from that one. `None` is the outer navigator.
    fn reshelled(&self, next: &[RouterEntry<R>]) -> SmallVec<[Option<RunKey>; 2]> {
        let stack = self.stack.borrow();
        let bottom = |entries: &[RouterEntry<R>], run: RunKey| {
            entries
                .iter()
                .find(|entry| entry.runs.contains(&run))
                .map(|entry| entry.key)
        };
        let mut levels = SmallVec::new();
        for entry in next {
            let mut level = None;
            for &run in &entry.runs {
                let was = bottom(&stack, run);
                if was.is_some() && was != bottom(next, run) && !levels.contains(&level) {
                    levels.push(level);
                }
                level = Some(run);
            }
        }
        levels
    }
}

/// The runs an edit made `within` one keeps its entries in: that run, which
/// holds the entry `top`, and those above it. None for an edit of the whole
/// stack.
fn held_within<R>(top: Option<&RouterEntry<R>>, within: Option<RunKey>) -> RunPath {
    top.zip(within)
        .and_then(|(top, run)| {
            let depth = top.runs.iter().position(|held| *held == run)?;
            Some(RunPath::from_slice(&top.runs[..=depth]))
        })
        .unwrap_or_default()
}
