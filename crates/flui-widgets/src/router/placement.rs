//! How a Router's entries become pages: the outer navigator shows one page
//! per entry in no run and one shell per run, and the navigator of a run's
//! `Outlet` one page per entry of the run in no run inside it and one shell
//! per run inside it (ADR-0443 §2).
//!
//! An edit builds the pages it adds ([`RouterShared::prepare`]), commits the
//! entries, then brings each navigator to what the entries say it shows
//! ([`RouterShared::sync`]): the pages both share
//! from the bottom stay, a page added on top is pushed, a top page replaced
//! is replaced, pages above the shared part pop, what is under a shell that
//! stays is replaced there with no entrance, and any other change
//! replaces the tail with the new top alone running its entrance. A pop a
//! navigator makes reaches the entries the other way, through its observer
//! and [`RouterShared::pages`].

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_view::BoxedView;
use flui_view::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use super::level::{LevelHost, NestedValue, RootLevel, RouteValue};
use super::parked::ParkedEntries;
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared, blank_route};
use super::run::{
    EntryKey, EntryRoute, LevelPage, PageContent, PageContents, RunKey, RunPath, RunPlacement,
    RunRecord, RunScopeData, ShellContent, ShellRoute,
};
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::lifecycle::Terminal;
use crate::navigator::maybe_pop::tell_entry_left;
use crate::navigator::page_stack::{OfEntry, PagesOf};
use crate::navigator::pop_scope::{PartScopes, PopEntryRegistry};
use crate::navigator::route::AnyResult;
use crate::navigator::{
    NavigatorHandle, PageRoute, RouteAnimation, RouteId, RoutePageBuilder, RouteTransitionsBuilder,
    WeakNavigatorHandle,
};
use crate::semantics::Semantics;

/// A page a Router places: what it is popped with is its entry's result.
pub(super) type EntryPage = PageRoute<OfEntry>;

/// A page whose content is `content`, named `name`, that scopes a
/// semantics route (and names it with what `label` answers at each
/// build), and runs `transitions` when they are set at its build.
pub(super) fn entry_page(
    content: impl Fn(&dyn BuildContext) -> BoxedView + 'static,
    name: &str,
    label: impl Fn() -> Option<String> + 'static,
    transitions: &Rc<RefCell<Option<RouteTransitionsBuilder>>>,
    duration: Option<Duration>,
) -> EntryPage {
    let page: RoutePageBuilder = Rc::new(
        move |ctx: &dyn BuildContext, _: &RouteAnimation, _: &RouteAnimation| {
            let mut semantics = Semantics::new()
                .scopes_route(true)
                .explicit_child_nodes(true);
            if let Some(label) = label() {
                semantics = semantics.names_route(true).label(label);
            }
            semantics.child(content(ctx)).boxed()
        },
    );
    // A level with transitions gives every page it places a builder that
    // reads them at each build, so new transitions reach this page. A
    // level with none leaves the page to adopt the ambient
    // `PageTransitions` page builder when its navigator installs it, as
    // any page given no transitions does (ADR-0221 D2): under a
    // `MaterialApp` a Router's pages run the theme's transition.
    let transitions = transitions.borrow().is_some().then(|| {
        let transitions = Terminal::new(Rc::clone(transitions));
        let read: RouteTransitionsBuilder = Rc::new(
            move |ctx: &dyn BuildContext,
                  animation: &RouteAnimation,
                  secondary: &RouteAnimation,
                  child: BoxedView| {
                let current = transitions.borrow().clone();
                match current {
                    Some(transitions) => transitions(ctx, animation, secondary, child),
                    None => child,
                }
            },
        );
        read
    });
    let page = PageRoute::from_builders(page, transitions).named(name.to_owned());
    match duration {
        Some(duration) => page.transition_duration(duration),
        None => page,
    }
}

/// The runs an edit starts, recorded when it commits: an edit refused or
/// unwound before its commit leaves no record behind.
pub(super) type StartedRuns = Vec<(RunKey, RunRecord)>;

/// The pages an edit places, built before it commits, each under what it
/// shows: a route's `Clone`, `to_path` or label that panics while they are
/// built leaves the stack and every navigator as they were.
pub(super) type PreparedPages = FxHashMap<PageContents, EntryPage>;

/// What an edit drops beside the entries it took off the stack: the records of
/// the runs that left, the parked entries that left, then the results of the
/// entries that left, which complete as they drop.
pub(super) type Retired<R> = (
    RouterRetiredValues<RunRecord>,
    RouterRetiredValues<RouterEntry<R>>,
    RouterRetiredValues<Box<dyn AwaitedResult>>,
);

/// What is inside a shell and hears it leave, in that order.
pub(super) type PagesInside = Vec<Inside>;

/// Where some of the scopes inside a shell are. Weak, as an `Outlet` owns its
/// navigator and `Branches` its slots.
#[derive(Clone)]
pub(super) enum Inside {
    /// On a page of an `Outlet`.
    Page(WeakNavigatorHandle, RouteId),
    /// In the shell of a slot of `Branches`.
    Slot(Weak<PartScopes>),
}

impl Inside {
    /// The page, which a slot has none of.
    pub(super) fn page(&self) -> Option<(NavigatorHandle, RouteId)> {
        match self {
            Self::Page(navigator, page) => Some((navigator.upgrade()?, *page)),
            Self::Slot(_) => None,
        }
    }

    pub(super) fn scopes(&self) -> Option<PopEntryRegistry> {
        match self {
            Self::Page(navigator, page) => navigator.upgrade()?.route_scopes(*page),
            Self::Slot(part) => Some(part.upgrade()?.registry().clone()),
        }
    }
}

/// How one navigator, the outer one or an `Outlet`'s, follows the entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Follows {
    /// It shows what they say.
    InStep,
    /// An edit committed and has not brought it into step, or user code
    /// panicked before it did. The next edit does, since a push and a pop take
    /// the navigator to be in step.
    Behind,
    /// It is behind and builds a page. An edit made by that page's code still
    /// brings it into step first, building the page once more.
    Building,
    /// Such an edit builds the page once more. One made by the page's code
    /// then leaves the level as it is, so code that navigates each time it
    /// runs ends: the syncs under way read the stack again after it.
    BuildingAgain,
}

impl Follows {
    /// Whether an edit brings the level into step before it moves the stack.
    fn is_behind(self) -> bool {
        matches!(self, Self::Behind | Self::Building)
    }
}

/// Marks a level as [building](Follows::Building) while a page of it is built,
/// and as it was after, by an unwind too.
struct BuildingPages<'a, R: Routable> {
    shared: &'a RouterShared<R>,
    level: Option<RunKey>,
    was: Follows,
}

impl<'a, R: Routable> BuildingPages<'a, R> {
    fn enter(shared: &'a RouterShared<R>, level: Option<RunKey>) -> Self {
        let was = shared.follows(level);
        let now = match was {
            Follows::InStep | Follows::Behind => Follows::Building,
            Follows::Building | Follows::BuildingAgain => Follows::BuildingAgain,
        };
        shared.set_follows(level, now);
        Self { shared, level, was }
    }
}

impl<R: Routable> Drop for BuildingPages<'_, R> {
    fn drop(&mut self) {
        self.shared.set_follows(self.level, self.was);
    }
}

pub(super) const OWN_TYPE: &str = "BUG: a Router's entries hold values of its own route type";

impl<R: Routable> RouterShared<R> {
    /// The runs an entry for `route` placed above `below` is held by, one for
    /// each `#[nest]` variant on the way down the value: those of `held`, the
    /// run of `below` while `route` is the same variants with the same
    /// prefix parameters, and new runs, added to `started`, from there on.
    /// From the depth `starts` on they are new in any case.
    pub(super) fn runs_for(
        &self,
        route: &R,
        below: Option<&RouterEntry<R>>,
        held: &[RunKey],
        starts: Option<usize>,
        started: &mut StartedRuns,
    ) -> RunPath {
        let mut runs = RunPath::new();
        let mut value: &dyn NestedValue = route;
        // The value of `below` at the same level, while every run so far is
        // one of its own.
        let mut under = below.map(|below| &*below.route as &dyn NestedValue);
        while let Some(child) = value.child() {
            let depth = runs.len();
            let theirs = below.and_then(|below| below.runs.get(depth).copied());
            let continued = if let Some(&run) = held.get(depth) {
                theirs == Some(run)
            } else {
                let apart = starts.is_some_and(|starts| depth + 1 >= starts);
                !apart && under.is_some_and(|under| value.continues(under))
            };
            under = under.filter(|_| continued).and_then(NestedValue::child);
            let run = held.get(depth).copied().or(theirs.filter(|_| continued));
            runs.push(run.unwrap_or_else(|| {
                let run = self.keys.run();
                started.push((run, RunRecord::new(depth + 1)));
                run
            }));
            value = child;
        }
        runs
    }

    /// The page that shows `page_contents` on the outer navigator (`placement`
    /// `None`) or on the one `placement` registered, built from `route`: the
    /// entry itself, or the bottom entry of the run whose shell it is.
    pub(super) fn level_page(
        &self,
        placement: Option<&dyn RunPlacement>,
        page_contents: PageContents,
        route: &Rc<R>,
    ) -> EntryPage {
        match (placement, page_contents) {
            (_, PageContents::Shell(run)) => self.shell_page(placement, run, route),
            (None, PageContents::Entry(key)) => self.page(key, route),
            (_, PageContents::Blank) => unreachable!("BUG: no entry is shown by the blank page"),
            (Some(placement), PageContents::Entry(key)) => {
                let page = Terminal::new(placement.page());
                let entry_route = Rc::new(EntryRoute::new(
                    self.this.clone(),
                    key,
                    Rc::new((**route).clone()) as RouteValue,
                ));
                let label = placement.entry_label(&entry_route);
                entry_page(
                    move |ctx| page(&*entry_route.show(), ctx),
                    route.to_path().as_str(),
                    label,
                    &placement.transitions(),
                    placement.transition_duration(),
                )
            }
        }
    }

    /// Update the route value of kept entries in place (matched by [`EntryKey`]
    /// when only `#[query]` fields changed), bumping their revisions and
    /// scheduling page rebuilds on the outer navigator and every enclosing
    /// shell `Outlet` navigator without remounting.
    pub(super) fn update_in_place(&self, updates: Vec<(EntryKey, Rc<R>)>) {
        if updates.is_empty() {
            return;
        }
        let mut levels: SmallVec<[Option<RunKey>; 3]> = SmallVec::new();
        let mut within: SmallVec<[RunKey; 4]> = SmallVec::new();
        let retired = {
            let mut stack = self.stack.borrow_mut();
            let mut retired = Vec::with_capacity(updates.len());
            for (key, next_route) in updates {
                if let Some(entry) = stack.iter_mut().find(|entry| entry.key == key) {
                    let prev = std::mem::replace(&mut entry.route, next_route);
                    entry.revision = entry.revision.wrapping_add(1);
                    if !levels.contains(&None) {
                        levels.push(None);
                    }
                    for &run in &entry.runs {
                        if !levels.contains(&Some(run)) {
                            levels.push(Some(run));
                        }
                    }
                    retired.push(prev);
                    for &run in &entry.runs {
                        if !within.contains(&run) {
                            within.push(run);
                        }
                    }
                }
            }
            RouterRetiredValues(retired)
        };
        for level in levels {
            let shows = level.map_or_else(|| self.navigator().ok(), |run| self.outlet_of(run));
            if let Some(navigator) = shows {
                navigator.rebuild_pages();
            }
        }
        // A shell `Branches` keeps is built from its run's bottom entry.
        for run in within {
            if self.places_slots(run) {
                self.sync_slots(run);
            }
        }
        drop(retired);
    }

    /// The shell of `run`, whose bottom entry is `route`, on the navigator
    /// `placement` registered or on the outer one, built under the scopes its
    /// `Outlet` and the run's handles read. Its name is that of the entry it
    /// opened with, whatever entry a nested edit puts there later: a route's
    /// name is fixed when it is placed.
    fn shell_page(
        &self,
        placement: Option<&dyn RunPlacement>,
        run: RunKey,
        route: &Rc<R>,
    ) -> EntryPage {
        let shell = Rc::new(ShellRoute::new(
            self.this.clone(),
            run,
            Rc::clone(route) as RouteValue,
        ));
        let name = route.to_path();
        let Some(placement) = placement else {
            let host: Rc<dyn LevelHost<R>> = Rc::new(RootLevel(self.this.clone()));
            let scope = RunScopeData::new(host.clone(), &**route, run, &shell);
            let builder = Terminal::new(Rc::clone(&self.page));
            let level = Rc::clone(&host);
            let page: LevelPage = Rc::new(move |route: &dyn Any, ctx: &dyn BuildContext| {
                let page = builder.borrow().clone();
                page(level.value(route).expect(OWN_TYPE), ctx)
            });
            let label = Rc::clone(&shell);
            return entry_page(
                self.scoped_shell(run, &shell, scope, page),
                name.as_str(),
                move || {
                    host.value(&*label.route())
                        .expect(OWN_TYPE)
                        .semantics_label()
                },
                &self.transitions,
                self.transition_duration.get(),
            );
        };
        let scope = placement.nested_scope(run, &**route, &shell);
        let label = placement.shell_label(&shell);
        entry_page(
            self.scoped_shell(run, &shell, scope, placement.page()),
            name.as_str(),
            label,
            &placement.transitions(),
            placement.transition_duration(),
        )
    }

    /// The content of the shell of `run`: `page` for the run's bottom entry,
    /// under `scope`.
    pub(super) fn scoped_shell(
        &self,
        run: RunKey,
        shell: &Rc<ShellRoute>,
        scope: Rc<RunScopeData>,
        page: LevelPage,
    ) -> impl Fn(&dyn BuildContext) -> BoxedView + 'static {
        let page = Terminal::new(page);
        let (shared, shell, scoped) = (self.this.clone(), Rc::clone(shell), Rc::clone(&scope));
        let content: PageContent = Rc::new(move |ctx: &dyn BuildContext| {
            let content = page(&*shell.show(), ctx);
            if let Some(shared) = shared.upgrade() {
                shared.await_outlet(run, &scoped);
            }
            content
        });
        move |_ctx| {
            let content = ShellContent {
                build: Rc::clone(&content),
            };
            (scope.scope)(&scope, content.boxed())
        }
    }

    /// The mounted navigator of the `Outlet` that shows `run`.
    pub(super) fn outlet_of(&self, run: RunKey) -> Option<NavigatorHandle> {
        let runs = self.runs.borrow();
        let placement = runs.get(&run)?.outlet.clone();
        drop(runs);
        placement?.navigator().filter(NavigatorHandle::is_mounted)
    }

    /// The shell of `run` built under `scope`: look, once, whether it mounts
    /// an `Outlet` of the run.
    fn await_outlet(&self, run: RunKey, scope: &Rc<RunScopeData>) {
        if scope.looked.get() {
            return;
        }
        let known = self
            .runs
            .borrow_mut()
            .get_mut(&run)
            .map(|record| record.awaiting.replace(Rc::clone(scope)));
        // One look at a time: a look that finds the shell not laid out yet
        // looks again itself.
        if let Some(None) = known {
            self.look_for_outlet(run);
        }
        drop(known);
    }

    /// Look at the end of the next frame for the `Outlet` that `run` awaits.
    fn look_for_outlet(&self, run: RunKey) {
        let post_frame = self.navigator().ok().and_then(|it| it.post_frame_handle());
        let Some(post_frame) = post_frame else {
            return;
        };
        let shared = self.this.clone();
        // Refused only once the scheduler has closed: no frame will show the
        // shell.
        let _ = post_frame.schedule(move |_timing| {
            if let Some(shared) = shared.upgrade() {
                shared.report_missing_outlet(run);
            }
        });
    }

    /// Report that the shell of `run` mounted no `Outlet`: the entries stay on
    /// the stack with no page to show them. A shell not laid out yet, under a
    /// page that covers it or the Router, say, is looked at again after the
    /// next frame: a `LayoutBuilder` in it has built nothing. That asks for
    /// no frame, so it costs nothing while the application is idle.
    fn report_missing_outlet(&self, run: RunKey) {
        if !self.mounted.get() {
            return;
        }
        let missing = self
            .runs
            .borrow()
            .get(&run)
            .map(|record| record.outlet.is_none());
        let Some(missing) = missing else {
            return;
        };
        if missing && !self.is_laid_out(run) {
            self.look_for_outlet(run);
            return;
        }
        let looked = self
            .runs
            .borrow_mut()
            .get_mut(&run)
            .and_then(|record| record.awaiting.take());
        let Some(scope) = looked else {
            return;
        };
        scope.looked.set(true);
        if missing && !scope.mismatched.get() {
            tracing::error!(
                variant = scope.variant,
                child = scope.child_name,
                "the shell of a Router's run of `{}` mounted no `Outlet<{}>` or `Branches`: the run's pages are \
                 on the stack and none is shown",
                scope.variant,
                scope.child_name,
            );
        }
    }

    /// Whether the shell of `run` has been laid out: its page, or the shell
    /// whose `Branches` mounts it.
    fn is_laid_out(&self, run: RunKey) -> bool {
        let page = self
            .pages
            .borrow()
            .iter()
            .find(|(_, page_contents)| **page_contents == PageContents::Shell(run))
            .map(|(id, _)| *id);
        let host = self.entries_in(run).first().and_then(|entry| {
            let level = entry.runs.iter().position(|held| *held == run)?;
            level.checked_sub(1).map(|above| entry.runs[above])
        });
        if let Some(host) = host.filter(|host| self.places_slots(*host)) {
            return self.is_laid_out(host);
        }
        // The shell is on the navigator of the level above.
        let shows = host.map_or_else(|| self.navigator().ok(), |above| self.outlet_of(above));
        let laid_out = |page, navigator: &NavigatorHandle| {
            let shell = navigator.route_subtree(page)?;
            let tree = navigator.render_tree()?;
            tree.with(|owner| owner.box_size(shell.render_id))
        };
        page.zip(shows)
            .is_some_and(|(page, navigator)| laid_out(page, &navigator).is_some())
    }

    /// What the navigator of `level` (`None`: the outer one) shows when the
    /// stack is `entries`, bottom to top, each with the route its page is
    /// built from. `depth` is the depth of `level`'s run.
    fn desired_in(
        entries: &[RouterEntry<R>],
        level: Option<RunKey>,
        depth: usize,
    ) -> Vec<(PageContents, Rc<R>)> {
        let mut page_contents: Vec<(PageContents, Rc<R>)> = Vec::new();
        for entry in entries {
            if level.is_some() && entry.runs.get(depth - 1).copied() != level {
                continue;
            }
            let page = entry.page_at(depth);
            if page_contents.last().is_some_and(|(last, _)| *last == page) {
                continue;
            }
            page_contents.push((page, Rc::clone(&entry.route)));
        }
        page_contents
    }

    /// The depth of `run`: how many runs hold its entries, itself included.
    fn depth_of(&self, run: RunKey) -> usize {
        let runs = self.runs.borrow();
        runs.get(&run)
            .expect("BUG: the pages asked for are those of a recorded run")
            .depth
    }

    /// What the navigator of `level` (`None`: the outer one) shows, bottom
    /// to top, each with the route its page is built from.
    fn desired(&self, level: Option<RunKey>) -> Vec<(PageContents, Rc<R>)> {
        let depth = match level {
            None => 0,
            Some(run) => match self.runs.borrow().get(&run) {
                Some(record) => record.depth,
                None => return Vec::new(),
            },
        };
        match level {
            None => Self::desired_in(&self.stack.borrow(), None, depth),
            Some(run) => Self::desired_in(&self.entries_in(run), level, depth),
        }
    }

    /// The pages of this router present on `navigator`, bottom to top.
    fn shown_on(&self, navigator: &NavigatorHandle) -> Vec<(RouteId, PageContents)> {
        let ids = navigator.present_route_ids();
        let pages = self.pages.borrow();
        ids.into_iter()
            .filter_map(|id| pages.get(&id).map(|page_contents| (id, *page_contents)))
            .collect()
    }

    /// The blank page the outer navigator shows while the stack is empty.
    pub(super) fn blank_page(&self) -> Option<RouteId> {
        let pages = self.pages.borrow();
        let blank = pages
            .iter()
            .find(|(_, page_contents)| **page_contents == PageContents::Blank);
        blank.map(|(id, _)| *id)
    }

    /// Build every page the navigators lack to show `entries`, before they
    /// are committed: on each navigator, the pages above the part it shares
    /// with them from the bottom. A run's `Outlet` registered later builds
    /// its own pages when it registers.
    pub(super) fn prepare(&self, entries: &[RouterEntry<R>]) -> PreparedPages {
        let mut prepared = PreparedPages::default();
        if let Ok(outer) = self.navigator() {
            self.prepare_level(&outer, entries, None, &mut prepared);
        }
        let mut placed: Vec<RunKey> = Vec::new();
        for entry in entries {
            for &run in &entry.runs {
                if !placed.contains(&run) {
                    placed.push(run);
                }
            }
        }
        for run in placed {
            let placement = self
                .runs
                .borrow()
                .get(&run)
                .and_then(|record| record.outlet.clone());
            let Some(placement) = placement else {
                continue;
            };
            if let Some(navigator) = placement.navigator() {
                self.prepare_level(&navigator, entries, Some((run, &*placement)), &mut prepared);
            }
        }
        prepared
    }

    /// [`prepare`](Self::prepare) for one navigator.
    fn prepare_level(
        &self,
        navigator: &NavigatorHandle,
        entries: &[RouterEntry<R>],
        level: Option<(RunKey, &dyn RunPlacement)>,
        prepared: &mut PreparedPages,
    ) {
        let desired = Self::desired_in(
            entries,
            level.map(|(run, _)| run),
            level.map_or(0, |(run, _)| self.depth_of(run)),
        );
        let current = self.shown_on(navigator);
        let common = current
            .iter()
            .zip(&desired)
            .take_while(|((_, have), (want, _))| have == want)
            .count();
        for (page_contents, route) in &desired[common..] {
            if current[common..]
                .iter()
                .any(|(_, have)| have == page_contents)
            {
                continue;
            }
            let page =
                self.level_page(level.map(|(_, placement)| placement), *page_contents, route);
            prepared.insert(*page_contents, page);
        }
    }

    /// Bring every navigator to what the entries say it shows: the outer
    /// one, then each run's `Outlet`, bottom to top, placing the pages
    /// `prepared` holds.
    pub(super) fn sync(&self, prepared: &mut PreparedPages) -> Result<(), super::RouterError> {
        self.navigator()?;
        let placed = self.fall_behind();
        let mut failure = FirstPanic::new();
        failure.contain(|| {
            self.sync_outer_with(prepared);
            for &run in &placed {
                self.sync_run_with(run, prepared);
            }
        });
        if failure.is_held() {
            // The next edit ends this sync, but `Branches` may be built before
            // that, and a slot that left takes its scopes with it then.
            for &run in &placed {
                failure.contain(|| self.tell_slots(run));
            }
        }
        failure.resume();
        Ok(())
    }

    /// Mark every level as behind the entries until it is synced, so a panic
    /// before that leaves it for the next edit to end. The runs the stack
    /// holds, bottom to top, then those only parked entries are in: a `recheck`
    /// cuts those too, and their `Outlet`s may be mounted in `Branches`.
    pub(super) fn fall_behind(&self) -> Vec<RunKey> {
        let mut placed: Vec<RunKey> = Vec::new();
        let (stack, parked_entries) = (self.stack.borrow(), self.parked_entries.borrow());
        let entries = stack
            .iter()
            .chain(parked_entries.iter().flat_map(|it| &it.entries));
        for entry in entries {
            for &run in &entry.runs {
                if !placed.contains(&run) {
                    placed.push(run);
                }
            }
        }
        drop((stack, parked_entries));
        self.set_follows(None, Follows::Behind);
        for &run in &placed {
            self.set_follows(Some(run), Follows::Behind);
        }
        placed
    }

    /// Bring the outer navigator to the entries, placing the pages `prepared`
    /// holds. Whether a page or a popup moved.
    fn sync_outer_with(&self, prepared: &mut PreparedPages) -> bool {
        let moved = self
            .navigator()
            .is_ok_and(|outer| self.sync_level(&outer, None, prepared));
        self.set_follows(None, Follows::InStep);
        moved
    }

    /// Bring the navigator of `run`'s `Outlet`, if one is registered, to
    /// the run's entries.
    pub(super) fn sync_run(&self, run: RunKey) {
        self.sync_run_with(run, &mut PreparedPages::default());
    }

    /// [`sync_run`](Self::sync_run), placing the pages `prepared` holds. An
    /// `Outlet` whose navigator has not mounted yet builds again instead, and
    /// [seeds](Self::seed_run) the entries as they are then. Whether a page or
    /// a popup moved.
    fn sync_run_with(&self, run: RunKey, prepared: &mut PreparedPages) -> bool {
        let placement = self
            .runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.clone());
        let shows = placement
            .as_ref()
            .and_then(|placement| Some((placement, placement.navigator()?)));
        let moved = match shows {
            Some((placement, navigator)) if navigator.is_mounted() => {
                if self.follows(Some(run)) == Follows::InStep {
                    self.set_follows(Some(run), Follows::Behind);
                }
                self.sync_level(&navigator, Some((run, &**placement)), prepared)
            }
            Some((placement, _)) => {
                placement.rebuild();
                false
            }
            // `Branches` mounts slots instead; the `Outlet` that registers
            // builds the run's pages.
            None => {
                let slots = placement.is_some_and(|placement| placement.places_slots());
                if slots {
                    self.sync_slots(run);
                }
                slots && self.tell_slots(run)
            }
        };
        self.set_follows(Some(run), Follows::InStep);
        moved
    }

    /// Seed the entries of `run` on its `Outlet`'s navigator, which flushes
    /// them once when it mounts. The `Outlet` calls it in the build that
    /// mounts the navigator, so no edit comes between: until then the pages
    /// map holds none of them, and a pop or a replacement moves entries
    /// alone. Every page is built before the first is seeded, so a route's
    /// code that panics leaves nothing seeded.
    pub(super) fn seed_run(&self, run: RunKey) {
        let placement = self
            .runs
            .borrow()
            .get(&run)
            .and_then(|record| record.outlet.clone());
        let Some(placement) = placement else {
            return;
        };
        let Some(navigator) = placement
            .navigator()
            .filter(|navigator| !navigator.is_mounted())
        else {
            return;
        };
        // The shell may mount after another branch has taken its place: it
        // shows its own pages as it leaves.
        let entries = RouterRetiredValues(self.entries_in(run));
        let desired = Self::desired_in(&entries.0, Some(run), self.depth_of(run));
        let current = self.shown_on(&navigator);
        if !current
            .iter()
            .map(|(_, page_contents)| page_contents)
            .eq(desired
                .iter()
                .take(current.len())
                .map(|(page_contents, _)| page_contents))
        {
            return;
        }
        let pages: Vec<(PageContents, EntryPage)> = desired[current.len()..]
            .iter()
            .map(|(page_contents, route)| {
                (
                    *page_contents,
                    self.level_page(Some(&*placement), *page_contents, route),
                )
            })
            .collect();
        for (shown, page) in pages {
            let id = navigator.seed_page(page);
            self.pages.borrow_mut().insert(id, shown);
        }
    }

    /// How the navigator of `level` follows the entries: the outer one, or
    /// that of a run.
    fn set_follows(&self, level: Option<RunKey>, follows: Follows) {
        let Some(run) = level else {
            self.outer_follows.set(follows);
            return;
        };
        if let Some(record) = self.runs.borrow_mut().get_mut(&run) {
            record.follows = follows;
        }
    }

    fn follows(&self, level: Option<RunKey>) -> Follows {
        let Some(run) = level else {
            return self.outer_follows.get();
        };
        self.runs
            .borrow()
            .get(&run)
            .map_or(Follows::InStep, |record| record.follows)
    }

    /// The outermost run a panic left [behind](Follows::is_behind).
    fn first_run_behind(&self) -> Option<RunKey> {
        let runs = self.runs.borrow();
        if !runs.values().any(|record| record.follows.is_behind()) {
            return None;
        }
        let (stack, parked_entries) = (self.stack.borrow(), self.parked_entries.borrow());
        let parked_entries = parked_entries.iter().flat_map(|it| &it.entries);
        stack
            .iter()
            .chain(parked_entries)
            .flat_map(|entry| &entry.runs)
            .copied()
            .find(|run| {
                runs.get(run)
                    .is_some_and(|record| record.follows.is_behind())
            })
    }

    /// End every sync a panic cut short, the outer navigator's and each
    /// run's. Whether a page or a popup moved.
    ///
    /// It builds pages and pops, whose code may navigate: the caller reads the
    /// stack after it.
    pub(super) fn end_cut_syncs(&self) -> bool {
        let mut moved = false;
        loop {
            let mut prepared = PreparedPages::default();
            moved |= if self.outer_follows.get().is_behind() {
                self.sync_outer_with(&mut prepared)
            } else if let Some(run) = self.first_run_behind() {
                self.sync_run_with(run, &mut prepared)
            } else {
                return moved;
            };
        }
    }

    /// Whether `level` still places its run: another `Outlet` may have taken
    /// the run over, or the run left, while user code ran.
    fn places(&self, level: Option<(RunKey, &dyn RunPlacement)>) -> bool {
        let Some((run, placement)) = level else {
            return true;
        };
        self.runs.borrow().get(&run).is_some_and(|record| {
            record
                .outlet
                .as_ref()
                .is_some_and(|outlet| std::ptr::addr_eq(&raw const **outlet, placement))
        })
    }

    /// Whether the page `id` shows an entry, a parked one included. A popup
    /// does not.
    fn stays(&self, id: RouteId) -> bool {
        let pages = self.pages.borrow();
        let (stack, parked_entries) = (self.stack.borrow(), self.parked_entries.borrow());
        let mut entries = stack
            .iter()
            .chain(parked_entries.iter().flat_map(|it| &it.entries));
        pages
            .get(&id)
            .is_some_and(|page_contents| entries.any(|entry| page_contents.stands_for(entry)))
    }
    /// Show the blank page on the outer `navigator` in place of everything there.
    /// Whether a page or a popup moved.
    fn show_blank(&self, navigator: &NavigatorHandle) -> bool {
        let leaving = navigator.present_route_ids();
        if self.blank_page().is_some_and(|blank| leaving == [blank]) {
            return false;
        }
        navigator.replace_tail(None, Vec::new(), blank_route(), |ids| {
            let mut pages = self.pages.borrow_mut();
            for id in &leaving {
                pages.remove(id);
            }
            pages.extend(ids.into_iter().map(|id| (id, PageContents::Blank)));
        });
        true
    }

    /// Bring `navigator`, mounted, the outer one or the one `level` placed,
    /// to what the entries say it shows, taking each page from `prepared` and
    /// building one it lacks there: a page observers asked for after the edit
    /// prepared.
    ///
    /// Building a page and dismissing a popup run user code, which may
    /// navigate: after either, and after each page that leaves, the entries and
    /// the pages are read again, so
    /// the change made last is the one shown. Whether a page or a popup moved.
    fn sync_level(
        &self,
        navigator: &NavigatorHandle,
        level: Option<(RunKey, &dyn RunPlacement)>,
        prepared: &mut PreparedPages,
    ) -> bool {
        let key = level.map(|(run, _)| run);
        let mut moved = false;
        let mut dismissed = false;
        let mut extra = usize::MAX;
        loop {
            if !navigator.is_mounted() || !self.places(level) {
                return moved;
            }
            let desired = self.desired(key);
            if desired.is_empty() {
                return moved || (key.is_none() && self.show_blank(navigator));
            }
            let current = self.shown_on(navigator);
            let common = current
                .iter()
                .zip(&desired)
                .take_while(|((_, have), (want, _))| have == want)
                .count();
            if common == desired.len() {
                let above = current.len() - common;
                // None is left, or the navigator refused to pop.
                if above == 0 || above >= extra {
                    return moved;
                }
                extra = above;
                moved = true;
                // A page of a branch that is not shown leaves without its exit,
                // whose animation would stand still until the branch is back.
                if key.is_some_and(|run| self.is_parked(run)) {
                    for (id, _) in current[common..].iter().rev() {
                        navigator.take_off(*id, None);
                    }
                    continue;
                }
                // The scope of a page that leaves may move the stack, and the
                // navigator with it: what stays is read at each pop.
                let mut first = FirstPanic::new();
                if first
                    .contain(|| navigator.pop_until(|id| self.stays(id)))
                    .is_none()
                {
                    // A page under the one that failed leaves as the next edit
                    // ends this one, which looks for pages alone.
                    self.dismiss_popups(navigator, &mut first);
                }
                first.resume();
                continue;
            }
            // A page that is here, a shell whose tabs the edit went to from over
            // other pages, stays as it is: what is under it is replaced there,
            // the popups of the pages that leave with them.
            let at = |page_contents: PageContents| {
                current[common..]
                    .iter()
                    .position(|(_, have)| *have == page_contents)
            };
            let stays =
                desired[common..]
                    .iter()
                    .enumerate()
                    .find_map(|(place, (page_contents, _))| {
                        Some((common + place, common + at(*page_contents)?))
                    });
            let added = &desired[common..stays.map_or(desired.len(), |(place, _)| place)];
            let mut built = false;
            for (page_contents, route) in added {
                if !prepared.contains_key(page_contents) {
                    let _building = BuildingPages::enter(self, key);
                    let page = self.level_page(
                        level.map(|(_, placement)| placement),
                        *page_contents,
                        route,
                    );
                    prepared.insert(*page_contents, page);
                    built = true;
                }
            }
            if built {
                continue;
            }
            let mut page = |page_contents: PageContents| {
                prepared
                    .remove(&page_contents)
                    .expect("BUG: every page added was built above")
            };
            let keep = common.checked_sub(1).map(|index| current[index].0);
            if let Some((_, stays)) = stays {
                let below = added
                    .iter()
                    .map(|(page_contents, _)| page(*page_contents))
                    .collect();
                navigator.replace_under(keep, below, current[stays].0, |ids| {
                    let mut pages = self.pages.borrow_mut();
                    for (id, _) in &current[common..stays] {
                        pages.remove(id);
                    }
                    pages.extend(
                        ids.into_iter()
                            .zip(added.iter().map(|(page_contents, _)| *page_contents)),
                    );
                });
                moved = true;
                continue;
            }
            // A navigator that shows none of the Router's pages may hold
            // those of a run its `Outlet` left: the replacement below takes
            // them.
            if common == current.len() && added.len() == 1 && common > 0 {
                let page_contents = added[0].0;
                navigator.push_page(page(page_contents), |id| {
                    self.pages.borrow_mut().insert(id, page_contents);
                });
                return true;
            }
            if !dismissed && !current.is_empty() {
                // The popups above the level's top page belong to it: they
                // go before any page does.
                dismissed = true;
                let covered = navigator.current();
                let mut first = FirstPanic::new();
                self.dismiss_popups(navigator, &mut first);
                first.resume();
                moved |= navigator.current() != covered;
                continue;
            }
            if current.len() == common + 1 && added.len() == 1 {
                let target = current[common].0;
                let page_contents = added[0].0;
                navigator.push_replacement_page(target, page(page_contents), |id| {
                    let mut pages = self.pages.borrow_mut();
                    pages.remove(&target);
                    pages.insert(id, page_contents);
                });
                return true;
            }
            let (top, below) = added.split_last().expect("BUG: `added` is not empty");
            let below: Vec<EntryPage> = below
                .iter()
                .map(|(page_contents, _)| page(*page_contents))
                .collect();
            let top = page(top.0);
            let leaving: Vec<RouteId> = current[common..].iter().map(|(id, _)| *id).collect();
            let added: Vec<PageContents> = added
                .iter()
                .map(|(page_contents, _)| *page_contents)
                .collect();
            navigator.replace_tail(keep, below, top, |ids| {
                let mut pages = self.pages.borrow_mut();
                for id in &leaving {
                    pages.remove(id);
                }
                pages.extend(ids.into_iter().zip(added));
            });
            return true;
        }
    }

    /// Make `entries` the stack, record the runs they hold, `started` among them,
    /// and take out the runs none of them holds. What the edit retires comes
    /// back, to be dropped once the navigators follow: it runs user code.
    pub(super) fn commit(
        &self,
        entries: Vec<RouterEntry<R>>,
        started: StartedRuns,
    ) -> (Retired<R>, RouterRetiredValues<RouterEntry<R>>) {
        self.commit_switch(entries, started, Vec::new(), None)
    }

    /// [`commit`](Self::commit) of an edit that parks `parked_entries` and may add an
    /// entry that owns `result`.
    pub(super) fn commit_switch(
        &self,
        entries: Vec<RouterEntry<R>>,
        started: StartedRuns,
        parked_entries: Vec<ParkedEntries<R>>,
        result: Option<(EntryKey, Box<dyn AwaitedResult>)>,
    ) -> (Retired<R>, RouterRetiredValues<RouterEntry<R>>) {
        let replaced = self.hold_parked(parked_entries);
        let old = std::mem::replace(&mut *self.stack.borrow_mut(), entries);
        self.results.borrow_mut().extend(result);
        {
            let stack = self.stack.borrow();
            let mut runs = self.runs.borrow_mut();
            runs.extend(started);
            // Route code the edit ran before this commit may have made an
            // edit of its own that dropped a run this one keeps.
            for entry in stack.iter() {
                for (level, &run) in entry.runs.iter().enumerate() {
                    runs.entry(run).or_insert_with(|| RunRecord::new(level + 1));
                }
            }
        }
        let mut retired = self.prune(&old);
        retired.1.0.extend(replaced);
        (retired, RouterRetiredValues(old))
    }

    /// Take out the parked entries whose branched run has left or shows their
    /// branch, the record of each run no entry holds, releasing its `Outlet`,
    /// and the result of each entry that has left, which completes as it drops.
    /// `old` is the stack before the edit: the pages in the runs that leave with
    /// it are [kept](Self::keep_pages_inside) for their shells.
    pub(super) fn prune(&self, old: &[RouterEntry<R>]) -> Retired<R> {
        let unparked = self.take_unparked();
        let (released, left) = {
            let stack = self.stack.borrow();
            let parked_entries = self.parked_entries.borrow();
            let entries = || {
                stack
                    .iter()
                    .chain(parked_entries.iter().flat_map(|it| &it.entries))
            };
            let held: FxHashSet<RunKey> = entries()
                .flat_map(|entry| entry.runs.iter().copied())
                .collect();
            let released: Vec<(RunKey, RunRecord)> = self
                .runs
                .borrow_mut()
                .extract_if(|run, _| !held.contains(run))
                .collect();
            let left: Vec<Box<dyn AwaitedResult>> = self
                .results
                .borrow_mut()
                .extract_if(.., |(key, _)| !entries().any(|entry| entry.key == *key))
                .map(|(_, result)| result)
                .collect();
            (released, left)
        };
        self.keep_pages_inside(old, &released);
        for (_, record) in &released {
            if let Some(placement) = &record.outlet {
                self.release_placement(&**placement);
            }
        }
        (
            RouterRetiredValues(released.into_iter().map(|(_, record)| record).collect()),
            RouterRetiredValues(unparked),
            RouterRetiredValues(left),
        )
    }

    /// Keep what is inside each shell whose run is among `released`, for the
    /// scopes that hear the shell leave: from the top one down, those a stack
    /// with no nest would pop in turn, each shell between after the last page
    /// inside it. `old` is the stack the runs were on. Parked entries are
    /// dropped, not popped (ADR-0443 §4), and are not told.
    ///
    /// A slot of `Branches` has no page to keep them by. What an edit pops of a
    /// branched run that stays is kept on that run's record, until its
    /// [slots](Self::tell_slots) follow.
    fn keep_pages_inside(&self, old: &[RouterEntry<R>], released: &[(RunKey, RunRecord)]) {
        let pages = self.pages.borrow();
        let mut kept = self.left_inside.borrow_mut();
        kept.retain(|(shell, _)| pages.contains_key(shell));
        if released.is_empty() {
            return;
        }
        let mut told = RunPath::new();
        for entry in old.iter().rev() {
            let left = |run: &RunKey| released.iter().any(|(key, _)| key == run);
            let Some(depth) = entry.runs.iter().position(left) else {
                continue;
            };
            let run = entry.runs[depth];
            if told.contains(&run) {
                continue;
            }
            told.push(run);
            let shell = pages
                .iter()
                .find(|(_, it)| **it == PageContents::Shell(run));
            if let Some((&shell, _)) = shell {
                if !kept.iter().any(|(held, _)| *held == shell) {
                    let mut inside = PagesInside::new();
                    Self::pages_under(run, old, released, &pages, &mut inside);
                    kept.push((shell, inside));
                }
                continue;
            }
            let within = depth.checked_sub(1).map(|above| entry.runs[above]);
            if let Some(within) = within.filter(|within| self.pops_slots(*within, depth, old))
                && let Some(branched) = self.runs.borrow_mut().get_mut(&within)
            {
                let mut left = std::mem::take(&mut branched.left_slots);
                Self::slot_under(branched, run, old, released, &pages, &mut left);
                branched.left_slots = left;
            }
        }
    }

    /// Whether the edit of `old` left the branched run `within`, at `depth`, the
    /// shells it had without those on top. An `Outlet` would pop those then, and
    /// tell nobody of the ones another shell takes the place of.
    fn pops_slots(&self, within: RunKey, depth: usize, old: &[RouterEntry<R>]) -> bool {
        let before = Self::desired_in(old, Some(within), depth);
        let after = Self::desired_in(&self.stack.borrow(), Some(within), depth);
        let stays = before.iter().zip(&after).all(|((a, _), (b, _))| a == b);
        self.places_slots(within) && !after.is_empty() && after.len() < before.len() && stays
    }

    /// Add what is in the slot `run` of `branched` to `inside`, its shell last.
    /// The slot is told on its own from here on, not as a part of the page
    /// around it.
    fn slot_under(
        branched: &RunRecord,
        run: RunKey,
        old: &[RouterEntry<R>],
        released: &[(RunKey, RunRecord)],
        pages: &FxHashMap<RouteId, PageContents>,
        inside: &mut PagesInside,
    ) {
        Self::pages_under(run, old, released, pages, inside);
        let Some((_, slot)) = released.iter().find(|(key, _)| *key == run) else {
            return;
        };
        let Some((_, part)) = branched.parts.iter().find(|(of, _)| *of == slot.id) else {
            return;
        };
        if let Some(part) = part.upgrade() {
            part.set_shown(false);
        }
        inside.push(Inside::Slot(part.clone()));
    }

    /// Add what is under the shell of `run` to `inside`. The pages are read from
    /// the `Outlet`s, not from the entries: a page a panic kept on the screen
    /// leaves too.
    fn pages_under(
        run: RunKey,
        old: &[RouterEntry<R>],
        released: &[(RunKey, RunRecord)],
        pages: &FxHashMap<RouteId, PageContents>,
        inside: &mut PagesInside,
    ) {
        let record = released.iter().find(|(key, _)| *key == run);
        let Some(record) = record.map(|(_, record)| record) else {
            return;
        };
        let Some(placement) = &record.outlet else {
            return;
        };
        let Some(navigator) = placement.navigator() else {
            // Those of an edit whose sync has not come to them yet.
            inside.extend(record.left_slots.iter().cloned());
            let mut told = RunPath::new();
            for entry in old.iter().rev() {
                let mut runs = entry.runs.iter().skip_while(|held| **held != run).skip(1);
                if let Some(&slot) = runs.next().filter(|slot| !told.contains(slot)) {
                    told.push(slot);
                    Self::slot_under(record, slot, old, released, pages, inside);
                }
            }
            return;
        };
        for id in navigator.present_route_ids().into_iter().rev() {
            let Some(page_contents) = pages.get(&id) else {
                continue;
            };
            if let PageContents::Shell(inner) = page_contents {
                Self::pages_under(*inner, old, released, pages, inside);
            }
            inside.push(Inside::Page(navigator.downgrade(), id));
        }
    }

    /// Tell the scopes in the slots that left the branched run `run` that they
    /// did, once its `Branches` follows. Whether one left.
    fn tell_slots(&self, run: RunKey) -> bool {
        let left = self.take_left_slots(run);
        let scopes = left.iter().filter_map(Inside::scopes);
        let scopes: Vec<_> = scopes.flat_map(|scopes| scopes.hearers()).collect();
        let shell = self.navigator().ok().and_then(|outer| outer.current());
        let Some(shell) = shell.filter(|_| !scopes.is_empty()) else {
            return !left.is_empty();
        };
        let mut failure = FirstPanic::new();
        tell_entry_left(shell, scopes, None, None, &mut failure);
        failure.resume();
        true
    }

    /// The slots that left the branched run `run` and were not told yet.
    pub(super) fn take_left_slots(&self, run: RunKey) -> PagesInside {
        let mut runs = self.runs.borrow_mut();
        let record = runs.get_mut(&run);
        record.map_or_else(PagesInside::new, |it| std::mem::take(&mut it.left_slots))
    }

    /// Give `value` to the result of the entry `key`, which no page shows, as
    /// it is popped with it. Gives it back when nobody waits for a value of its
    /// type: the caller drops it once the entry is off the stack, since its
    /// `Drop` may navigate.
    pub(super) fn give(&self, key: EntryKey, value: AnyResult) -> Option<AnyResult> {
        let mut results = self.results.borrow_mut();
        match results.iter_mut().find(|(entry, _)| *entry == key) {
            Some((_, result)) => result.give(value),
            None => Some(value),
        }
    }

    /// Take the result of the entry `key` out of the stack's keeping, for
    /// whoever tells the entry's pages that it left.
    pub(super) fn claim(&self, key: EntryKey) -> Option<Box<dyn AwaitedResult>> {
        let mut results = self.results.borrow_mut();
        let place = results.iter().position(|(entry, _)| *entry == key)?;
        Some(results.remove(place).1)
    }

    /// Stop observing `placement`'s navigator and forget its pages: its
    /// `Outlet` unmounted, or its run left the stack.
    pub(super) fn release_placement(&self, placement: &dyn RunPlacement) {
        let Some(navigator) = placement.navigator() else {
            return;
        };
        navigator.remove_observer(placement.observer());
        navigator.set_pages_of(PagesOf::Released);
        let ids = navigator.present_route_ids();
        let mut pages = self.pages.borrow_mut();
        for id in ids {
            pages.remove(&id);
        }
    }

    /// Push `entry`, whose first `shared` runs hold the top entry, onto the
    /// navigator of the `Outlet` of the innermost of them. Before an `Outlet`
    /// places that run, the entry joins the stack alone and the `Outlet`
    /// places it when it registers.
    ///
    /// Gives `entry` back when `holds` says that the runs it was given are no
    /// longer the ones to take: route code that ran for this push, or for its
    /// page, edited the stack.
    pub(super) fn push_into_run(
        &self,
        shared: usize,
        entry: RouterEntry<R>,
        started: &mut StartedRuns,
        result: &mut Option<Box<dyn AwaitedResult>>,
        holds: &dyn Fn() -> bool,
    ) -> Result<(), RouterEntry<R>> {
        let runs = RunPath::from_slice(&entry.runs[..shared]);
        let run = *runs.last().expect("BUG: the push continues a run");
        // Whether the top entry shares those runs still, and their branches.
        let placed = || {
            let shares = |top: &RouterEntry<R>| !Self::switches(&entry.route, top, shared);
            holds() && self.tops(run) && self.stack.borrow().last().is_some_and(shares)
        };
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
            let page_contents = entry.page_at(shared);
            let page = self.level_page(Some(&*placement), page_contents, &entry.route);
            if !placed() {
                return Err(entry);
            }
            let mut added = Some((entry, result.take()));
            navigator.push_page(page, |id| {
                self.pages.borrow_mut().insert(id, page_contents);
                if let Some((entry, result)) = added.take() {
                    self.add_top(entry, result, started);
                }
            });
            return Ok(());
        }
        if !placed() {
            return Err(entry);
        }
        self.add_top(entry, result.take(), started);
        // The `Outlet` of a level above may not have mounted its navigator
        // either: its build places the shell this run is shown in.
        for run in runs {
            self.sync_run(run);
        }
        Ok(())
    }

    /// Put `entry` on top of the stack, with the runs it starts and the
    /// `result` it owns.
    pub(super) fn add_top(
        &self,
        entry: RouterEntry<R>,
        result: Option<Box<dyn AwaitedResult>>,
        started: &mut StartedRuns,
    ) {
        self.results
            .borrow_mut()
            .extend(result.map(|result| (entry.key, result)));
        self.stack.borrow_mut().push(entry);
        self.runs.borrow_mut().extend(started.drain(..));
    }

    /// Bring the stack and the navigators into step before a pop reads which
    /// entry is on top. Whether a page or a popup moved.
    pub(super) fn catch_up_top(&self) -> bool {
        self.forget_left();
        self.end_cut_syncs()
    }

    /// Forget the pages that have left their navigator, before an edit that
    /// builds on the top entry reads which it is. A navigator runs the scopes
    /// of a page it pops before the Router hears of the pop, and a scope may
    /// navigate: a push would extend the run that leaves, and a `go` keep the
    /// entry that leaves, both of which go once the pop is told. A `replace`
    /// swaps the entry that leaves, which the scope was shown.
    ///
    /// Nothing while a navigator's history is busy: a route's own hook
    /// navigates from inside a flush, whose pops are told as it ends.
    pub(super) fn forget_left(&self) {
        let mut left: SmallVec<[RouteId; 16]> = self.pages.borrow().keys().copied().collect();
        if let Ok(outer) = self.navigator()
            && !outer.retain_absent(&mut left)
        {
            return;
        }
        for record in self.runs.borrow().values() {
            let outlet = record.outlet.as_ref().and_then(|it| it.navigator());
            if outlet.is_some_and(|outlet| !outlet.retain_absent(&mut left)) {
                return;
            }
        }
        for id in left {
            self.forget(id);
        }
    }

    /// Whether `run` holds the top entry.
    pub(super) fn tops(&self, run: RunKey) -> bool {
        self.stack
            .borrow()
            .last()
            .is_some_and(|entry| entry.runs.contains(&run))
    }

    /// The outermost `Outlet`'s navigator, of those that show the top entry,
    /// with a popup above its top page: it covers every level below.
    pub(super) fn covering_popup(&self) -> Option<NavigatorHandle> {
        let mut placements = self.top_placements().into_iter().rev();
        placements.find(|inner| self.popup_on_top(inner))
    }

    /// What a pop takes, when no popup is on the outer navigator: the popup
    /// that covers the levels below it, else the top entry, off the innermost
    /// `Outlet` that has a page below its top one, so the shells that hold
    /// another entry stay.
    pub(super) fn pop_target(&self) -> PopTarget {
        if let Some(covered) = self.covering_popup() {
            return PopTarget::Inner(covered);
        }
        let Some(top) = self.top_entry() else {
            return PopTarget::Outer;
        };
        for (level, &run) in top.runs.iter().enumerate().rev() {
            if let Some(inner) = self.outlet_of(run)
                && (self.shown_on(&inner).len() > 1
                    || inner.current().is_some_and(|id| inner.pops_internally(id)))
            {
                return PopTarget::Inner(inner);
            }
            if self.depth_of_slot_below() == Some(level + 1) {
                return PopTarget::Slot;
            }
            if self.is_unplaced(&top, level + 1) {
                return PopTarget::Unplaced;
            }
        }
        PopTarget::Outer
    }

    /// The navigators of the `Outlet`s that show the top entry, innermost
    /// first.
    pub(super) fn top_placements(&self) -> SmallVec<[NavigatorHandle; 3]> {
        self.placements_inside(0)
    }

    /// [`top_placements`](Self::top_placements) without those of the `depth`
    /// outermost runs.
    pub(super) fn placements_inside(&self, depth: usize) -> SmallVec<[NavigatorHandle; 3]> {
        let top = self.top_entry();
        let runs = top.as_ref().map_or(&[][..], |top| &top.runs[depth..]);
        runs.iter()
            .rev()
            .filter_map(|&run| self.outlet_of(run))
            .collect()
    }

    /// Whether the run at `depth` that holds `top`, the top entry, holds
    /// another below it and its `Outlet` shows no page for `top`. `Branches`
    /// shows none for any.
    fn is_unplaced(&self, top: &RouterEntry<R>, depth: usize) -> bool {
        let shares = {
            let stack = self.stack.borrow();
            matches!(&stack[..], [.., below, _] if below.shared_depth(top) >= depth)
        };
        let page = top.page_at(depth);
        shares
            && !self.places_slots(top.runs[depth - 1])
            && !self
                .pages
                .borrow()
                .values()
                .any(|page_contents| *page_contents == page)
    }

    /// Whether no page shows the top entry: an `Outlet` of a run that holds
    /// another entry has not placed it.
    pub(super) fn top_is_unplaced(&self) -> bool {
        self.top_entry()
            .is_some_and(|top| (1..=top.runs.len()).any(|depth| self.is_unplaced(&top, depth)))
    }

    /// Take the top entry off the stack.
    pub(super) fn take_top(&self) -> (Retired<R>, RouterRetiredValues<RouterEntry<R>>) {
        let mut entries = self.stack.borrow().clone();
        entries.pop();
        self.commit(entries, StartedRuns::new())
    }
}

/// Where a pop of the Router's stack goes: see [`RouterShared::pop_target`].
pub(super) enum PopTarget {
    /// The navigator of an `Outlet`.
    Inner(NavigatorHandle),
    /// The top entry has no page, and leaves the stack alone.
    Unplaced,
    /// The top entry leaves the slot `Branches` shows it in.
    Slot,
    /// The outer navigator's top page.
    Outer,
}
