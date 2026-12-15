//! How a Router's entries become pages: one page per entry in no run and
//! one shell per run on the outer navigator, and one page per entry of a run
//! on the navigator of the run's `Outlet` (ADR-0443 §2).
//!
//! An edit commits the entries first, then brings each navigator to what
//! the entries say it shows ([`RouterShared::sync`]): the pages both share
//! from the bottom stay, a page added on top is pushed, a top page replaced
//! is replaced, pages above the shared part pop, and any other change
//! replaces the tail with the new top alone running its entrance. A pop a
//! navigator makes reaches the entries the other way, through its observer
//! and [`RouterShared::pages`].

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_view::BoxedView;
use flui_view::prelude::*;
use rustc_hash::FxHashSet;
use smallvec::smallvec;

use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared};
use super::run::{LeaveResult, RunKey, RunPath, RunPlacement, RunRecord, RunScopeData, Shown};
use crate::navigator::lifecycle::Terminal;
use crate::navigator::result::{Completer, RouteResult};
use crate::navigator::{NavigatorHandle, PageRoute, RouteId, RouteTransitionsBuilder};
use crate::semantics::Semantics;

/// A page whose content is `content`, named `name`, that scopes a semantics
/// route (and names it with `label`), and runs `transitions` when they are
/// set at its build.
pub(super) fn routed_page<T: 'static>(
    content: impl Fn(&dyn BuildContext) -> BoxedView + 'static,
    name: &str,
    label: Option<String>,
    transitions: &Rc<RefCell<Option<RouteTransitionsBuilder>>>,
    duration: Option<Duration>,
) -> PageRoute<T> {
    let mut page = PageRoute::<T>::new(move |ctx, _animation, _secondary| {
        let mut semantics = Semantics::new()
            .scopes_route(true)
            .explicit_child_nodes(true);
        if let Some(label) = &label {
            semantics = semantics.names_route(true).label(label.clone());
        }
        semantics.child(content(ctx)).boxed()
    })
    .named(name);
    // A level with transitions gives every page it places a builder that
    // reads them at each build, so new transitions reach this page. A level
    // with none leaves the page to adopt the ambient `PageTransitions` page
    // builder when its navigator installs it, as any page given no
    // transitions does (ADR-0221 D2): under a `MaterialApp` a Router's pages
    // run the theme's transition.
    if transitions.borrow().is_some() {
        let transitions = Terminal::new(Rc::clone(transitions));
        page = page.transitions(move |ctx, animation, secondary, child| {
            let current = transitions.borrow().clone();
            match current {
                Some(transitions) => transitions(ctx, animation, secondary, child),
                None => child,
            }
        });
    }
    if let Some(duration) = duration {
        page = page.transition_duration(duration);
    }
    page
}

/// The page for the entry `route` on the navigator of the `Outlet` that
/// `placement` registered.
fn inner_page<R: Routable, T: 'static>(
    placement: &dyn RunPlacement<R>,
    route: &Rc<R>,
) -> PageRoute<T> {
    let content = Terminal::new(placement.content(route));
    routed_page(
        move |ctx| content(ctx),
        route.to_path().as_str(),
        placement.label(route),
        &placement.transitions(),
        placement.transition_duration(),
    )
}

impl<R: Routable> RouterShared<R> {
    /// The runs an entry for `route` placed above `below` is held by: the
    /// run of `below` when `route` is the same `#[nest]` variant with the
    /// same printed prefix, a new run when `route` is a `#[nest]` variant,
    /// and none otherwise. The prefixes are printed with nothing borrowed.
    ///
    /// Only the outer route's variant is read: an entry's runs below the
    /// first level are not built yet.
    pub(super) fn runs_for(&self, route: &R, below: Option<&RouterEntry<R>>) -> RunPath {
        self.runs_joining(route, below.into_iter())
    }

    /// [`runs_for`](Self::runs_for) with the first of `candidates` whose run
    /// `route` continues, for a replacement, which may continue the run of
    /// the entry it replaces or of the one below.
    pub(super) fn runs_joining<'a>(
        &self,
        route: &R,
        candidates: impl Iterator<Item = &'a RouterEntry<R>>,
    ) -> RunPath
    where
        R: 'a,
    {
        let Some(site) = route.__nest_site() else {
            return RunPath::new();
        };
        for candidate in candidates {
            let Some(&run) = candidate.runs.first() else {
                continue;
            };
            if std::mem::discriminant(&*candidate.route) == site.variant()
                && site.prefix(&candidate.route) == site.prefix(route)
            {
                return smallvec![run];
            }
        }
        let run = self.keys.run();
        self.runs.borrow_mut().insert(
            run,
            RunRecord {
                depth: 1,
                site,
                outlet: None,
                unplaced: Vec::new(),
            },
        );
        smallvec![run]
    }

    /// The page on the outer navigator that shows `shown`, built from
    /// `route`: the entry itself, or the bottom entry of the run whose shell
    /// it is.
    pub(super) fn outer_page<T: 'static>(&self, shown: Shown, route: &R) -> PageRoute<T> {
        match shown {
            Shown::Entry(_) => self.page_route(route),
            Shown::Shell(run) => self.page_route_in(route, self.run_scope(run)),
        }
    }

    /// What the `Outlet` in the shell of `run` reads.
    fn run_scope(&self, run: RunKey) -> Option<Rc<RunScopeData>> {
        let runs = self.runs.borrow();
        let record = runs.get(&run)?;
        Some(Rc::new(RunScopeData {
            run,
            variant: record.site.variant_name(),
            child_type: record.site.child_type(),
            child_name: record.site.child_type_name(),
            level: record.site.level(self.this.clone(), run),
        }))
    }

    /// What the navigator of `level` (`None`: the outer one) shows, bottom
    /// to top, each with the route its page is built from.
    fn desired(&self, level: Option<RunKey>) -> Vec<(Shown, Rc<R>)> {
        let depth = match level {
            None => 0,
            Some(run) => match self.runs.borrow().get(&run) {
                Some(record) => record.depth,
                None => return Vec::new(),
            },
        };
        let stack = self.stack.borrow();
        let mut shown: Vec<(Shown, Rc<R>)> = Vec::new();
        for entry in stack.iter() {
            if level.is_some() && entry.runs.get(depth - 1).copied() != level {
                continue;
            }
            let page = match entry.runs.get(depth) {
                Some(&run) => Shown::Shell(run),
                None => Shown::Entry(entry.key),
            };
            if shown.last().is_some_and(|(last, _)| *last == page) {
                continue;
            }
            shown.push((page, Rc::clone(&entry.route)));
        }
        shown
    }

    /// The pages of this router present on `navigator`, bottom to top.
    fn shown_on(&self, navigator: &NavigatorHandle) -> Vec<(RouteId, Shown)> {
        let ids = navigator.present_route_ids();
        let pages = self.pages.borrow();
        ids.into_iter()
            .filter_map(|id| pages.get(&id).map(|shown| (id, *shown)))
            .collect()
    }

    /// Bring every navigator to what the entries say it shows: the outer
    /// one, then each run's `Outlet`, bottom to top.
    pub(super) fn sync(&self) -> Result<(), super::RouterError> {
        let outer = self.navigator()?;
        self.sync_level(&outer, None);
        let mut placed: Vec<RunKey> = Vec::new();
        for entry in self.stack.borrow().iter() {
            for &run in &entry.runs {
                if !placed.contains(&run) {
                    placed.push(run);
                }
            }
        }
        for run in placed {
            self.sync_run(run);
        }
        Ok(())
    }

    /// Bring the navigator of `run`'s `Outlet`, if one is registered, to
    /// the run's entries.
    pub(super) fn sync_run(&self, run: RunKey) {
        let placement = self
            .runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.clone());
        let Some(placement) = placement else {
            return;
        };
        if let Some(navigator) = placement.navigator() {
            self.sync_level(&navigator, Some((run, &*placement)));
        }
    }

    /// Bring `navigator`, the outer one or the one `level` placed, to what
    /// the entries say it shows. Before it mounts, the pages it lacks on
    /// top are seeded; it flushes them once when it mounts.
    fn sync_level(
        &self,
        navigator: &NavigatorHandle,
        level: Option<(RunKey, &dyn RunPlacement<R>)>,
    ) {
        let desired = self.desired(level.map(|(run, _)| run));
        if desired.is_empty() {
            return;
        }
        let page = |shown: Shown, route: &Rc<R>| -> PageRoute<()> {
            match level {
                None => self.outer_page(shown, route),
                Some((_, placement)) => inner_page(placement, route),
            }
        };
        let mut dismissed = false;
        loop {
            let current = self.shown_on(navigator);
            let common = current
                .iter()
                .zip(&desired)
                .take_while(|((_, have), (want, _))| have == want)
                .count();
            if !navigator.is_mounted() {
                if common == current.len() {
                    for (shown, route) in &desired[common..] {
                        let id = navigator.seed_page(page(*shown, route));
                        self.pages.borrow_mut().insert(id, *shown);
                    }
                }
                return;
            }
            if common == desired.len() {
                if common < current.len() {
                    let keep = current[common - 1].0;
                    navigator.pop_until(|id| id == keep);
                }
                return;
            }
            if common == current.len() && desired.len() == common + 1 {
                let (shown, route) = &desired[common];
                let shown = *shown;
                let ((), result) = navigator.push_page(page(shown, route), |id| {
                    self.pages.borrow_mut().insert(id, shown);
                });
                drop(result);
                return;
            }
            if !dismissed {
                // The popups above the level's top page belong to it: they
                // go before any page does. Their observers may navigate, so
                // the pages are read again.
                dismissed = true;
                navigator.pop_until(|id| self.pages.borrow().contains_key(&id));
                continue;
            }
            if current.len() == common + 1 && desired.len() == common + 1 {
                let target = current[common].0;
                let (shown, route) = &desired[common];
                let shown = *shown;
                navigator.push_replacement_page(target, page(shown, route), |id| {
                    let mut pages = self.pages.borrow_mut();
                    pages.remove(&target);
                    pages.insert(id, shown);
                });
                return;
            }
            let keep = common.checked_sub(1).map(|index| current[index].0);
            let (top_shown, top_route) = desired.last().expect("BUG: desired is not empty");
            let below: Vec<PageRoute<()>> = desired[common..desired.len() - 1]
                .iter()
                .map(|(shown, route)| page(*shown, route))
                .collect();
            let top = page(*top_shown, top_route);
            let leaving: Vec<RouteId> = current[common..].iter().map(|(id, _)| *id).collect();
            let added: Vec<Shown> = desired[common..].iter().map(|(shown, _)| *shown).collect();
            navigator.replace_tail(keep, below, top, |ids| {
                let mut pages = self.pages.borrow_mut();
                for id in &leaving {
                    pages.remove(id);
                }
                pages.extend(ids.into_iter().zip(added));
            });
            return;
        }
    }

    /// Make `entries` the stack, and drop the runs none of them holds. The
    /// old entries come back to be retired once the navigators follow.
    pub(super) fn commit(
        &self,
        entries: Vec<RouterEntry<R>>,
    ) -> RouterRetiredValues<RouterEntry<R>> {
        let old = std::mem::replace(&mut *self.stack.borrow_mut(), entries);
        self.prune_runs();
        RouterRetiredValues(old)
    }

    /// Drop the record of each run no entry holds, releasing its `Outlet`,
    /// and complete the results of pushes into a run whose entries have
    /// left before its `Outlet` placed them.
    pub(super) fn prune_runs(&self) {
        let (released, left) = {
            let stack = self.stack.borrow();
            let held: FxHashSet<RunKey> = stack
                .iter()
                .flat_map(|entry| entry.runs.iter().copied())
                .collect();
            let present: FxHashSet<_> = stack.iter().map(|entry| entry.key).collect();
            let mut runs = self.runs.borrow_mut();
            let released: Vec<RunRecord<R>> = runs
                .extract_if(|run, _| !held.contains(run))
                .map(|(_, record)| record)
                .collect();
            let mut left: Vec<LeaveResult> = Vec::new();
            for record in runs.values_mut() {
                for (key, result) in std::mem::take(&mut record.unplaced) {
                    if present.contains(&key) {
                        record.unplaced.push((key, result));
                    } else {
                        left.push(result);
                    }
                }
            }
            (released, left)
        };
        for record in &released {
            if let Some(placement) = &record.outlet {
                self.release_placement(&**placement);
            }
        }
        drop(RouterRetiredValues(released));
        drop(RouterRetiredValues(left));
    }

    /// Stop observing `placement`'s navigator and forget its pages: its
    /// `Outlet` unmounted, or its run left the stack.
    pub(super) fn release_placement(&self, placement: &dyn RunPlacement<R>) {
        let Some(navigator) = placement.navigator() else {
            return;
        };
        navigator.remove_observer(placement.observer());
        let ids = navigator.present_route_ids();
        let mut pages = self.pages.borrow_mut();
        for id in ids {
            pages.remove(&id);
        }
    }

    /// Push `entry`, which continues `run`, onto the navigator of the run's
    /// `Outlet`. Before an `Outlet` places the run, the entry joins the
    /// stack alone and the `Outlet` places it when it registers; its result
    /// then completes with no value when the entry leaves.
    pub(super) fn push_into_run<T: 'static>(
        &self,
        run: RunKey,
        entry: RouterEntry<R>,
    ) -> RouteResult<T> {
        let placement = self
            .runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.clone());
        let navigator = placement
            .as_ref()
            .and_then(|placement| placement.navigator())
            .filter(NavigatorHandle::is_mounted);
        if let (Some(placement), Some(navigator)) = (placement, navigator) {
            let key = entry.key;
            let page = inner_page::<R, T>(&*placement, &entry.route);
            let ((), result) = navigator.push_page(page, |id| {
                self.pages.borrow_mut().insert(id, Shown::Entry(key));
                self.stack.borrow_mut().push(entry);
            });
            return result;
        }
        let (completer, result) = Completer::<T>::new();
        let key = entry.key;
        self.stack.borrow_mut().push(entry);
        let leave = LeaveResult::new(move || {
            completer.complete(Ok(None));
        });
        let refused = match self.runs.borrow_mut().get_mut(&run) {
            Some(record) => {
                record.unplaced.push((key, leave));
                None
            }
            None => Some(leave),
        };
        drop(refused);
        self.sync_run(run);
        result
    }

    /// The navigator of the `Outlet` that shows the top entry, when it holds
    /// a page below that entry's: a pop there takes the top entry, or a
    /// popup above it, and leaves the shell.
    pub(super) fn inner_pop_target(&self) -> Option<NavigatorHandle> {
        let run = *self.top_entry()?.runs.first()?;
        let placement = self
            .runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.clone())?;
        let navigator = placement.navigator().filter(NavigatorHandle::is_mounted)?;
        (self.shown_on(&navigator).len() > 1).then_some(navigator)
    }

    /// Take the top entry off the stack when its run's `Outlet` has not
    /// placed it and the run holds another entry, so no page shows it.
    pub(super) fn take_unplaced_top(&self) -> Option<RouterRetiredValues<RouterEntry<R>>> {
        let top = self.top_entry()?;
        let run = *top.runs.first()?;
        let placed = self
            .pages
            .borrow()
            .values()
            .any(|shown| *shown == Shown::Entry(top.key));
        let below_in_run = {
            let stack = self.stack.borrow();
            stack.len() > 1 && stack[stack.len() - 2].runs.first() == Some(&run)
        };
        if placed || !below_in_run {
            return None;
        }
        let mut entries = self.stack.borrow().clone();
        entries.pop();
        Some(self.commit(entries))
    }
}
