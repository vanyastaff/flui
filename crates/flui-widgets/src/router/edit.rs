//! The edits of a Router's one stack (ADR-0443 §2): what a
//! [`RouterHandle`](super::RouterHandle) of any level and the presentation's
//! navigation intents end in. An edit made `within` a run moves that run's
//! entries and no other.

use std::rc::Rc;

use flui_foundation::MutatedDuringBuild;
use flui_foundation::panic::FirstPanic;
use flui_view::navigation::{RouteParseError, RoutePath};
use smallvec::SmallVec;

use super::blocker::BlockerCause;
use super::guard::{AdmittedEntry, NavigationCause, Redirects, RefusedEntry, leaves_out_root};
use super::handle::RouterError;
use super::parked::of_one_branch;
use super::placement::{PopTarget, StartedRuns};
use super::routable::Routable;
use super::router::{Editing, RouterEntry, RouterRetiredValues, RouterShared, stack_of};
use super::run::{EntryKey, RunKey, RunPath};
use crate::navigator::awaited_result::AwaitedResult;
use crate::navigator::route::AnyResult;
use crate::navigator::{NavigatorHandle, ResultType, RouteId};

/// The entries an edit takes off the stack. A branched run they hold may go on
/// under one the edit adds.
#[derive(Clone, Copy)]
pub(super) struct Leaving<'a, R> {
    entries: &'a [RouterEntry<R>],
    /// Whether those of a branch whose run goes on under another are parked. A
    /// replacement takes the entry it replaces for good.
    parks: bool,
}

impl<'a, R> Leaving<'a, R> {
    pub(super) const fn none() -> Self {
        Self {
            entries: &[],
            parks: false,
        }
    }

    const fn parked(self) -> &'a [RouterEntry<R>] {
        if self.parks { self.entries } else { &[] }
    }
}

/// How often one edit looks again for what is parked, once code it ran changed
/// that.
const MOST_LOOKS: usize = 3;

/// Whether `one` and `other` are the same values, one for one.
fn same_routes<R>(one: &RouterRetiredValues<Rc<R>>, other: &RouterRetiredValues<Rc<R>>) -> bool {
    one.0.len() == other.0.len() && one.0.iter().zip(&other.0).all(|(a, b)| Rc::ptr_eq(a, b))
}

/// How many popups whose code fails an edit takes off, so that one that
/// shows another failing one each time it goes ends.
const MOST_FAILURES: usize = 64;

impl<R: Routable> RouterShared<R> {
    /// Whether an edit may run now: the router is mounted, its guard is not
    /// deciding (ADR-0443 §5) and its UI runtime is not building (ADR-0330
    /// §3). A refusal from `build` is reported on
    /// the `flui.signals` target. The edit counts as running while the
    /// returned guard lives.
    pub(super) fn editable(&self) -> Result<Editing<'_>, RouterError> {
        if self.deciding.get() {
            return Err(RouterError::InGuard);
        }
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
        Err(if on_stack || self.is_parked(run) {
            RouterError::NotCurrent
        } else {
            RouterError::Disposed
        })
    }

    /// Pop the popups above the top page of `navigator`: they belong to it
    /// (ADR-0330 §2). One whose code panics as it goes keeps none of those
    /// under it: the first panic is `first`'s.
    pub(super) fn dismiss_popups(&self, navigator: &NavigatorHandle, first: &mut FirstPanic) {
        let is_page = |id| self.pages.borrow().contains_key(&id);
        for _ in 0..MOST_FAILURES {
            let top = navigator.current();
            if first.contain(|| navigator.pop_until(is_page)).is_some() {
                return;
            }
            // It failed before the popup left.
            if let Some(top) = top.filter(|&top| navigator.current() == Some(top) && !is_page(top))
            {
                first.contain(|| navigator.take_off(top, None));
            }
        }
    }

    /// Pop the popups that cover the `Outlet` of the innermost of `runs`:
    /// those above the top page of the outer navigator and of the `Outlet` of
    /// each run above it, outermost first. Whether there was one.
    fn dismiss_above(&self, outer: &NavigatorHandle, runs: &[RunKey]) -> bool {
        let above = runs.split_last().map_or(&[][..], |(_, above)| above);
        let mut dismissed = false;
        let mut first = FirstPanic::new();
        let mut dismiss = |navigator: &NavigatorHandle| {
            if self.popup_on_top(navigator) {
                dismissed = true;
                self.dismiss_popups(navigator, &mut first);
            }
        };
        dismiss(outer);
        for navigator in above.iter().filter_map(|&run| self.outlet_of(run)) {
            dismiss(&navigator);
        }
        first.resume();
        dismissed
    }

    /// [`dismiss_above`](Self::dismiss_above) for the runs of the top entry.
    fn dismiss_above_top(&self, outer: &NavigatorHandle) {
        let runs = self.top_entry().map_or_default(|top| top.runs);
        self.dismiss_above(outer, &runs);
    }

    /// The key of the top entry.
    pub(super) fn top_key(&self) -> Option<EntryKey> {
        self.stack.borrow().last().map(|top| top.key)
    }

    /// Whether a popup is above the top page of `navigator`.
    pub(super) fn popup_on_top(&self, navigator: &NavigatorHandle) -> bool {
        navigator
            .current()
            .is_some_and(|id| !self.pages.borrow().contains_key(&id))
    }

    /// Push `route`, whose entry owns `result`: its page goes on the outer
    /// navigator, or on the `Outlet`'s when the value continues the top run,
    /// which it does when the edit is made `within` that run.
    pub(super) fn push(
        &self,
        route: Rc<R>,
        within: Option<RunKey>,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError> {
        self.push_looking(route, within, result, MOST_LOOKS)
    }

    /// [`push`](Self::push), looking `looks` more times for what is parked.
    fn push_looking(
        &self,
        route: Rc<R>,
        within: Option<RunKey>,
        mut result: Option<Box<dyn AwaitedResult>>,
        looks: usize,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.forget_left();
        self.require_current(within)?;
        self.check_blockers(|| Some(route.to_path()), BlockerCause::Push)?;
        self.require_current(within)?;
        let awaited = result.is_some();
        let AdmittedEntry {
            route,
            returning,
            within,
        } = self.admit(route, within, NavigationCause::Push, awaited)?;
        self.require_current(within)?;
        // It builds pages, whose code may navigate.
        self.end_cut_syncs();
        self.require_current(within)?;
        if !returning.0.is_empty() {
            return self.push_branch(route, returning, within, result, looks);
        }
        let mut started = StartedRuns::new();
        let mut entry = RouterEntry {
            key: self.keys.entry(),
            route,
            runs: RunPath::new(),
            revision: 0,
        };
        let mut dismissed = false;
        let mut given_back = 0;
        let page = loop {
            started.clear();
            let top = self.top_entry();
            let held = held_within(top.as_ref(), within);
            // A value whose own code moves the stack each time its page is
            // built is not placed for ever. Built once more, it takes the
            // runs it was given while they hold the top; given back twice, it
            // starts a run of its own, inside the one the edit is made
            // within.
            let below = top.as_ref().filter(|_| given_back < 2);
            entry.runs = self.runs_for(&entry.route, below, &held, None, &mut started);
            let shared = below.map_or(held.len(), |below| entry.shared_depth(below));
            // An entry that keeps the runs it was given is of the branch the
            // top entry is of now, or switches.
            if top
                .as_ref()
                .is_some_and(|top| Self::switches(&entry.route, top, shared))
            {
                let none = RouterRetiredValues(Vec::new());
                return self.push_branch(entry.route, none, within, result, looks);
            }
            // The page's code may have moved the stack, so that the value
            // continues other runs than it did.
            let holds = || given_back > 0 || self.top_key() == top.as_ref().map(|top| top.key);
            if shared == 0 {
                let page = self.level_page(None, entry.page_at(0), &entry.route);
                if holds() {
                    break page;
                }
                given_back += 1;
                continue;
            }
            // A value that continues a run is a page of the `Outlet` of the
            // innermost run it continues: its own, or the shell of a run that
            // starts there. The shells above stay (ADR-0443 §2).
            //
            // That page goes under every popup of the levels above: those go
            // first, as `replace` dismisses them. Their observers may
            // navigate, so the top is read again.
            if !dismissed {
                dismissed = true;
                if self.dismiss_above(&navigator, &entry.runs[..shared]) {
                    self.require_current(within)?;
                    continue;
                }
            }
            entry = match self.push_into_run(shared, entry, &mut started, &mut result, &holds) {
                Ok(()) => return Ok(()),
                Err(entry) => entry,
            };
            // Given back: the run left, or was covered, while the value's own
            // code ran. An edit within the run is then refused; the outer
            // Router's is placed over what the stack holds now.
            self.require_current(within)?;
            given_back += 1;
        };
        let shown = entry.page_at(0);
        // An empty stack shows the blank page, which this one replaces.
        let blank = self.blank_page();
        let commit = |id| {
            {
                let mut pages = self.pages.borrow_mut();
                if let Some(blank) = blank {
                    pages.remove(&blank);
                }
                pages.insert(id, shown);
            }
            self.add_top(entry, result, &mut started);
        };
        match blank {
            Some(blank) => navigator.push_replacement_page(blank, page, commit),
            None => navigator.push_page(page, commit),
        }
        Ok(())
    }

    /// Push `route`, admitted, of another branch than the top entry's, or the
    /// entries `returning` in its place: those of the branch shown leave the
    /// stack for the parked ones. The last owns `result`.
    fn push_branch(
        &self,
        route: Rc<R>,
        mut returning: RouterRetiredValues<Rc<R>>,
        within: Option<RunKey>,
        result: Option<Box<dyn AwaitedResult>>,
        looks: usize,
    ) -> Result<(), RouterError> {
        let navigator = self.navigator()?;
        self.dismiss_above_top(&navigator);
        self.require_current(within)?;
        // The code of a page or a popup may have switched the branch, so that
        // other entries come back: the guard is asked about those.
        if looks > 0
            && result.is_none()
            && !same_routes(&returning, &self.returning_at_top(&route, false))
        {
            return self.push_looking(route, within, None, looks - 1);
        }
        if returning.0.is_empty() {
            returning.0.push(route);
        }
        let entries = self.entries();
        let held = held_within(entries.0.last(), within);
        self.apply_over(entries, returning, &held, within, Leaving::none(), result)
    }

    /// Replace the top entry with one for `route`. The value continues the
    /// run of the entry below it, or stays in the run the edit is made
    /// `within`, and in a branched run the replaced entry was in.
    pub(super) fn replace(&self, route: Rc<R>, within: Option<RunKey>) -> Result<(), RouterError> {
        self.replace_looking(route, within, MOST_LOOKS)
    }

    /// [`replace`](Self::replace), looking `looks` more times for what is
    /// parked.
    fn replace_looking(
        &self,
        route: Rc<R>,
        within: Option<RunKey>,
        looks: usize,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        let _told = self.announce_on_exit();
        self.require_current(within)?;
        self.check_blockers(|| Some(route.to_path()), BlockerCause::Replace)?;
        self.require_current(within)?;
        let AdmittedEntry {
            route,
            mut returning,
            within,
        } = self.admit(route, within, NavigationCause::Replace, false)?;
        self.require_current(within)?;
        self.dismiss_above_top(&navigator);
        self.require_current(within)?;
        // As in `push_branch`.
        if looks > 0 && !same_routes(&returning, &self.returning_at_top(&route, true)) {
            return self.replace_looking(route, within, looks - 1);
        }
        let mut next = self.entries();
        let held = held_within(next.0.last(), within);
        let replaced = RouterRetiredValues(Vec::from_iter(next.0.pop()));
        if returning.0.is_empty() {
            returning.0.push(route);
        }
        let leaving = Leaving {
            entries: &replaced.0,
            parks: false,
        };
        self.apply_over(next, returning, &held, within, leaving, None)
    }

    /// Pop the navigator that shows the top, with the value taken out of
    /// `result` when it goes: a popup, the outermost first, else the innermost
    /// `Outlet` that shows the top entry with another page below it, else the
    /// outer navigator's top page, unless it is the last.
    ///
    /// Refuses a value of another type than what is on top returns, and moves
    /// nothing (ADR-0443 §6). Answers `false` when the route's own
    /// `result_type` moved the top: what the caller meant to pop is covered or
    /// gone.
    pub(super) fn pop_top(
        &self,
        within: Option<RunKey>,
        result: &mut Option<AnyResult>,
    ) -> Result<bool, RouterError> {
        let _editing = self.editable()?;
        let navigator = self.navigator()?;
        self.require_current(within)?;
        // It may end a sync a panic cut short, which builds pages.
        self.catch_up_top();
        self.require_current(within)?;
        if !self.top_returns(&navigator, within, result.as_ref())? {
            return Ok(false);
        }
        // A popup is nothing a blocker holds: it is taken off before one is asked.
        if let Some((holds, _)) = self.top_popup(&navigator) {
            return Ok(holds.pop_erased(result.take()));
        }
        let target = self.pop_target();
        match &target {
            PopTarget::Inner(inner)
                if inner.current().is_some_and(|id| inner.pops_internally(id)) =>
            {
                return Ok(inner.pop_erased(result.take()));
            }
            PopTarget::Outer
                if navigator
                    .current()
                    .is_some_and(|id| navigator.pops_internally(id)) =>
            {
                return Ok(navigator.pop_erased(result.take()));
            }
            _ => {}
        }
        if matches!(target, PopTarget::Outer) && self.stack.borrow().len() <= 1 {
            return Ok(false);
        }
        let mut first = FirstPanic::new();
        let check = self.check_blockers_with(&mut first, None, || None, BlockerCause::Pop, true);
        if check.is_err() || first.is_held() {
            first.retire(result.take());
            first.resume();
            return Err(RouterError::Blocked);
        }
        self.require_current(within)?;
        let _suppress = self.suppress_nav_blockers();
        match self.pop_target() {
            PopTarget::Inner(inner) => Ok(inner.pop_erased(result.take())),
            PopTarget::Unplaced => Ok(self.pop_unplaced(result)),
            PopTarget::Slot => Ok(self.pop_slot(result)),
            PopTarget::Outer if self.stack.borrow().len() <= 1 => Ok(false),
            PopTarget::Outer => {
                let _told = self.announce_on_exit();
                Ok(navigator.pop_erased(result.take()))
            }
        }
    }

    /// The popup a pop would take off, on `navigator`, the outer one, or on an
    /// `Outlet`'s, with the navigator that holds it.
    fn top_popup(&self, navigator: &NavigatorHandle) -> Option<(NavigatorHandle, RouteId)> {
        let holds = if self.popup_on_top(navigator) {
            navigator.clone()
        } else {
            self.covering_popup()?
        };
        let popup = holds.current()?;
        Some((holds, popup))
    }

    /// Whether what is on top still is once it has said that it returns a value
    /// of `value`'s type: the route's own `result_type` may navigate. The error
    /// is the type it returns instead. No value fits every page.
    pub(super) fn top_returns(
        &self,
        navigator: &NavigatorHandle,
        within: Option<RunKey>,
        value: Option<&AnyResult>,
    ) -> Result<bool, RouterError> {
        let Some(value) = value else {
            return Ok(true);
        };
        let asked = value.result_type();
        let read = self.on_top(navigator);
        let declared = self.top_result_type(navigator);
        self.require_current(within)?;
        if self.on_top(navigator) != read {
            return Ok(false);
        }
        match declared {
            Some(declared) if declared != asked => Err(RouterError::ResultType { declared, asked }),
            _ => Ok(true),
        }
    }

    /// Pop the top entry, which no page shows, with the value taken out of
    /// `result`. Answers `false`, and gives the value to nobody, when a page
    /// shows it.
    pub(super) fn pop_unplaced(&self, result: &mut Option<AnyResult>) -> bool {
        // Told also when a result the entry held ends in a panic.
        let _told = self.announce_on_exit();
        let Some(top) = self.top_key().filter(|_| self.top_is_unplaced()) else {
            return false;
        };
        *result = result.take().and_then(|value| self.give(top, value));
        drop(self.take_top());
        // What nobody waits for drops with the entry off the stack.
        drop(result.take());
        true
    }

    /// What a pop would take off: the popup, if there is one, and the top
    /// entry.
    fn on_top(&self, navigator: &NavigatorHandle) -> (Option<RouteId>, Option<EntryKey>) {
        let popup = self.top_popup(navigator).map(|(_, popup)| popup);
        (popup, self.top_key())
    }

    /// What a pop would take off returns: a popup, else the top entry. `None`
    /// for an empty stack.
    fn top_result_type(&self, navigator: &NavigatorHandle) -> Option<ResultType> {
        if let Some((holds, popup)) = self.top_popup(navigator) {
            return holds.result_type(popup);
        }
        self.top_entry().map(|top| top.route.result_type())
    }

    /// Navigate to `path`, whose stack [`Routable::back_stack`] derives: how
    /// the outer handle and an inbound URL reach the router.
    pub(super) fn go_path(
        &self,
        path: &RoutePath,
        cause: NavigationCause,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let target = R::back_stack(path)?.into_iter().map(Rc::new).collect();
        let target = RouterRetiredValues(target);
        self.go_to(target, path, None, cause, Redirects::default())
    }

    /// How many entries of the stack an edit to `target` keeps, how many
    /// values of `target` they are, and how many entries there are.
    ///
    /// The routes' `==` runs on a snapshot, outside the stack's borrow, and may
    /// navigate: only the matching entries still in place are kept.
    fn kept_by(&self, target: &[Rc<R>], within: Option<RunKey>) -> (usize, usize, usize) {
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
            .zip(target)
            .take_while(|(entry, target)| *entry.route == ***target)
            .count();
        let stack = self.stack.borrow();
        let kept = stack
            .iter()
            .zip(&entries.0[..base + equal])
            .take_while(|(entry, kept)| entry.key == kept.key)
            .count();
        (kept, kept.saturating_sub(base), stack.len())
    }

    /// Reconcile the stack, or the part of it the edit is made `within`, to
    /// `target`, which `path` derived, once the guard admits every entry that
    /// adds. A redirect goes to its route's own stack, whatever the edit was
    /// made within, and `redirects` holds those that led here.
    pub(super) fn go_to(
        &self,
        mut target: RouterRetiredValues<Rc<R>>,
        path: &RoutePath,
        mut within: Option<RunKey>,
        cause: NavigationCause,
        mut redirects: Redirects,
    ) -> Result<(), RouterError> {
        let _editing = self.editable()?;
        let _told = self.announce_on_exit();
        let navigator = self.navigator()?;
        self.forget_left();
        if target.0.is_empty() {
            return Err(RouterError::Parse(RouteParseError::NoMatch {
                path: path.clone(),
            }));
        }
        self.require_current(within)?;
        // What the edit names, and what came back in place of its last one the
        // last time it was looked for.
        let mut location =
            RouterRetiredValues(of_one_branch::<R, _>(std::mem::take(&mut target.0)));
        target.0.clone_from(&location.0);
        // A `recheck` asks no blocker, where its redirect goes included.
        if cause != NavigationCause::Recheck && !self.blockers.borrow().is_empty() {
            let (initial_kept, initial_matched, initial_current) = self.kept_by(&target.0, within);
            if initial_matched != target.0.len() || initial_kept != initial_current {
                let target_top = target.0.last().cloned();
                self.check_blockers(
                    || {
                        target_top
                            .as_ref()
                            .map(|route| route.to_path())
                            .or_else(|| Some(path.clone()))
                    },
                    BlockerCause::Go,
                )?;
                self.require_current(within)?;
            }
        }
        let guard = self.guard();
        let from = self.top_entry().map(|top| top.route);
        let mut back = RouterRetiredValues(Vec::new());
        let mut looked = 0;
        // The values of `target` from here up are admitted.
        let mut admitted = target.0.len();
        let mut dismissed = false;
        let (kept, matched, current) = loop {
            // The code that ran may have parked the branch it goes to, or
            // brought it back. Code that does so each time is not followed for
            // ever.
            if looked < MOST_LOOKS {
                let now = self.returning_to(&location.0, within);
                if !same_routes(&back, &now) {
                    looked += 1;
                    let mut stack = location.0.clone();
                    if !now.0.is_empty() {
                        stack.pop();
                        stack.extend_from_slice(&now.0);
                    }
                    target = RouterRetiredValues(stack);
                    admitted = target.0.len();
                    back = now;
                }
            }
            // Read last: what is kept holds until user code runs.
            let prefix = self.kept_by(&target.0, within);
            let (kept, matched, current) = prefix;
            if let Some(guard) = guard.as_ref().filter(|_| matched < admitted) {
                let added = target.0[matched..admitted].iter().map(|to| &**to);
                match self.decide(guard, from.as_deref(), added, cause) {
                    // It may have popped a page: what is kept is read again.
                    None => {
                        admitted = matched;
                        continue;
                    }
                    Some(RefusedEntry { at: 0, .. })
                        if matched == 0 && leaves_out_root::<R>(&target.0) =>
                    {
                        drop(target.0.remove(0));
                        if location.0.len() > 1 {
                            drop(location.0.remove(0));
                        }
                        admitted -= 1;
                        continue;
                    }
                    Some(RefusedEntry { at, redirect: None }) => {
                        return Err(RouterError::Refused {
                            to: target.0[matched + at].to_path(),
                        });
                    }
                    Some(RefusedEntry {
                        redirect: Some(to), ..
                    }) => {
                        let at = || {
                            target
                                .0
                                .last()
                                .map_or_else(RoutePath::root, |to| to.to_path())
                        };
                        redirects.follow(at, to.to_path())?;
                        let stack = of_one_branch::<R, _>(stack_of(&to));
                        let stack = stack.into_iter().map(Rc::new).collect();
                        location = RouterRetiredValues(stack);
                        target = RouterRetiredValues(location.0.clone());
                        back = RouterRetiredValues(Vec::new());
                        admitted = target.0.len();
                        within = None;
                        continue;
                    }
                }
            }
            self.require_current(within)?;
            // An edit that moves an entry dismisses the popups first,
            // whichever navigator the entry is on. Their observers may
            // navigate: no cached index or kept-entry identity survives that
            // user-effect boundary, and an entry they took out is one the edit
            // adds, which the guard then decides.
            if !dismissed && (matched != target.0.len() || kept != current) {
                dismissed = true;
                self.dismiss_above_top(&navigator);
                if within.is_none() {
                    self.dismiss_under_leaving(&navigator, &target.0);
                }
                self.require_current(within)?;
                continue;
            }
            break prefix;
        };
        if matched == target.0.len() && kept == current {
            // A panic may have left other pages on the screen.
            self.end_cut_syncs();
            return Ok(());
        }
        // Entries whose page identity (`__same_page`) matches their target
        // counterpart (differing only in `#[query]` fields) are updated in
        // place without remounting or running a transition.
        let mut next = self.entries();
        let mut kept = kept.min(next.0.len());
        let mut matched = matched;
        let mut in_place: Vec<(EntryKey, Rc<R>)> = Vec::new();
        while kept < next.0.len() && matched < target.0.len() {
            let key = next.0[kept].key;
            let same = next.0[kept].route.__same_page(&target.0[matched]);
            // `__same_page` ran user code (`PartialEq` on path fields): verify
            // our `next` snapshot still matches `self.stack` key-for-key
            // whether `__same_page` returned `true` or `false`.
            let unchanged_stack = {
                let live = self.stack.borrow();
                live.len() == next.0.len()
                    && live.iter().zip(next.0.iter()).all(|(a, b)| a.key == b.key)
            };
            if !unchanged_stack {
                in_place.clear();
                let (re_kept, re_matched, _) = self.kept_by(&target.0, within);
                next = self.entries();
                kept = re_kept.min(next.0.len());
                matched = re_matched;
                break;
            }
            if !same {
                break;
            }
            let next_route = Rc::clone(&target.0[matched]);
            next.0[kept].route = Rc::clone(&next_route);
            next.0[kept].revision = next.0[kept].revision.wrapping_add(1);
            in_place.push((key, next_route));
            kept += 1;
            matched += 1;
        }
        if matched == target.0.len() && kept == next.0.len() {
            self.require_current(within)?;
            if !in_place.is_empty() {
                self.update_in_place(in_place);
            }
            self.end_cut_syncs();
            return Ok(());
        }
        drop(RouterRetiredValues(
            in_place.into_iter().map(|(_, route)| route).collect(),
        ));
        // When entries are also added or removed, `next.0[..kept]` carries the
        // updated `(route, revision)` values so `apply` prepares added pages,
        // checks `require_current`, and commits the entire switch atomically
        // before dropping any retired `#[query]` values.
        let held = held_within(next.0.last(), within);
        let leaving = RouterRetiredValues(next.0.split_off(kept));
        let added = RouterRetiredValues(target.0.split_off(matched));
        let leaving = Leaving {
            entries: &leaving.0,
            parks: true,
        };
        self.apply_over(next, added, &held, within, leaving, None)
    }

    /// Take off the popups on `navigator`, the outer one, between the last page a `go` to `target`
    /// keeps and the first it takes off, so that none is left under the pages it adds, however
    /// many those are.
    fn dismiss_under_leaving(&self, navigator: &NavigatorHandle, target: &[Rc<R>]) {
        let entries = self.entries();
        let kept = entries
            .0
            .iter()
            .zip(target)
            .take_while(|(entry, to)| *entry.route == ***to || entry.route.__same_page(to))
            .count();
        let (kept, leaving) = entries.0.split_at(kept);
        let Some(under) = kept.last().map(|entry| entry.page_at(0)) else {
            return;
        };
        if leaving.iter().all(|entry| entry.page_at(0) == under) {
            return;
        }
        let id = {
            let pages = self.pages.borrow();
            let shows = pages.iter().find(|(_, shown)| **shown == under);
            shows.map(|(&id, _)| id)
        };
        let popups = id.map_or_default(|id| self.popups_over(navigator, id));
        let mut first = FirstPanic::new();
        for popup in popups.into_iter().rev() {
            first.contain(|| navigator.take_off(popup, None));
        }
        first.resume();
    }

    /// What is parked for the branch whose root is the last of `location`, when
    /// a `go` to it made `within` a run adds that entry.
    fn returning_to(
        &self,
        location: &[Rc<R>],
        within: Option<RunKey>,
    ) -> RouterRetiredValues<Rc<R>> {
        let none = RouterRetiredValues(Vec::new());
        if self.parked_entries.borrow().is_empty() {
            return none;
        }
        let (kept, matched, _) = self.kept_by(location, within);
        let [between @ .., top] = &location[matched..] else {
            return none;
        };
        let entries = self.entries();
        let (next, leaving) = entries.0.split_at(kept.min(entries.0.len()));
        self.returning_over(top, next, leaving, between)
    }

    /// Make `next` with an entry for each of `added` on it the stack, the last
    /// owning `result`. Each stays in the runs `held`, which the edit is made
    /// within, and continues the runs of the entry below it, or a branched one
    /// of the entries `leaving`. A route that is parked in a run it continues
    /// comes back as the entry it was.
    pub(super) fn apply_over(
        &self,
        mut next: RouterRetiredValues<RouterEntry<R>>,
        mut added: RouterRetiredValues<Rc<R>>,
        held: &[RunKey],
        within: Option<RunKey>,
        leaving: Leaving<'_, R>,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError> {
        // The admitted values move into entries one at a time, the rest
        // staying in a guard, so an unwind retires them instead of dropping
        // them.
        added.0.reverse();
        let mut started = StartedRuns::new();
        while let Some(route) = added.0.pop() {
            let taken = Self::taken_over(&route, &next.0, leaving.entries);
            let held = if taken.len() > held.len() {
                &taken[..]
            } else {
                held
            };
            let below = next.0.last();
            let entry = self.parked_entry(&route, held, &next.0).or_else(|| {
                let below = below?;
                self.parked_entry(&route, &below.runs, &next.0)
            });
            let entry = entry.unwrap_or_else(|| RouterEntry {
                runs: self.runs_for(&route, below, held, None, &mut started),
                key: self.keys.entry(),
                route,
                revision: 0,
            });
            next.0.push(entry);
        }
        self.apply(next, started, within, leaving, result)
    }

    /// Make `next` the stack. Every page is built before the commit: user
    /// code that panics while one is built leaves the stack and the
    /// navigators as they were.
    fn apply(
        &self,
        mut next: RouterRetiredValues<RouterEntry<R>>,
        started: StartedRuns,
        within: Option<RunKey>,
        leaving: Leaving<'_, R>,
        result: Option<Box<dyn AwaitedResult>>,
    ) -> Result<(), RouterError> {
        let parked = Self::park(&mut next, leaving.parked());
        let mut prepared = self.prepare(&next.0);
        // The routes' code ran: a run it covered or dropped takes no edit.
        self.require_current(within)?;
        let reshelled = self.reshelled(&next.0);
        let result = next.0.last().map(|top| top.key).zip(result);
        let retired = self.commit_switch(std::mem::take(&mut next.0), started, parked, result);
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

    /// The levels that show a shell whose bottom entry changed in `next`, or
    /// that show an entry kept in `next` whose `revision` was bumped in place
    /// (`#[query]` update combined with added/removed entries). `None` is the
    /// outer navigator.
    fn reshelled(&self, next: &[RouterEntry<R>]) -> SmallVec<[Option<RunKey>; 3]> {
        let stack = self.stack.borrow();
        let bottom = |entries: &[RouterEntry<R>], run: RunKey| {
            entries
                .iter()
                .find(|entry| entry.runs.contains(&run))
                .map(|entry| entry.key)
        };
        let mut levels = SmallVec::new();
        for entry in next {
            let revision_changed = stack
                .iter()
                .find(|old| old.key == entry.key)
                .is_some_and(|old| old.revision != entry.revision);
            if revision_changed {
                if !levels.contains(&None) {
                    levels.push(None);
                }
                for &run in &entry.runs {
                    if !levels.contains(&Some(run)) {
                        levels.push(Some(run));
                    }
                }
            }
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
