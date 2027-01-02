//! The stacks of the branches a branched run does not show (ADR-0443 §4).
//!
//! A `#[nest("/", branches)]` run holds entries of one branch of its child at
//! a time. An edit that puts an entry of another branch there **switches**: the
//! run and its shell stay, the entries of the branch it leaves are parked with
//! the runs they hold and the results they own, and those parked for the branch
//! it goes to either come back, when the edit goes to that branch's root, or
//! give way to what the edit names. The parked entries are on no navigator's
//! stack, so no Back reaches them, and they leave with the branched run.

use std::borrow::Borrow;
use std::ops::Range;
use std::rc::Rc;

use super::level::NestedValue;
use super::opening::OpeningRoute;
use super::restore::RunStarts;
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared};
use super::run::{EntryKey, PageContents, RunKey, RunPath};
use crate::retirement::RetiredValues;

/// The entries of one branch that its branched run does not show, bottom to
/// top. Each holds the runs it held on the stack.
pub(super) struct ParkedEntries<R> {
    /// The run whose shell shows another branch.
    pub(super) branched: RunKey,
    /// Which branch of it these are of.
    pub(super) branch: usize,
    pub(super) entries: Vec<RouterEntry<R>>,
}

impl<R> ParkedEntries<R> {
    /// Whether `run` is a run these entries are in below the branched one: the
    /// runs above it, and it, hold the entries of the branch shown too.
    pub(super) fn holds(&self, run: RunKey) -> bool {
        self.entries.iter().any(|entry| {
            let place = |of: RunKey| entry.runs.iter().position(|held| *held == of);
            place(run) > place(self.branched)
        })
    }

    /// Whether what `page_contents` stands for came to be out of sight with this
    /// branch, and not with one inside it.
    pub(super) fn keeps(&self, page_contents: PageContents) -> bool {
        match page_contents {
            PageContents::Entry(key) => self.entries.iter().any(|entry| entry.key == key),
            PageContents::Shell(run) => self.holds(run),
            PageContents::Blank => false,
        }
    }
}

impl<R: Routable> RouterEntry<R> {
    /// The branch this entry is of in `run`, when that run holds it and is
    /// branched.
    pub(super) fn branch_in(&self, run: RunKey) -> Option<usize> {
        let depth = self.runs.iter().position(|held| *held == run)?;
        let mut value: &dyn NestedValue = &*self.route;
        for _ in 0..depth {
            value = value.child()?;
        }
        value.branch()
    }
}

/// Whether `value`, or a child of it at some level, is of a branched variant.
/// Runs no user code.
fn is_branched(value: &dyn NestedValue) -> bool {
    std::iter::successors(Some(value), |value| value.child()).any(|value| value.branch().is_some())
}

/// The first level at which `value` and `other`, of one run at each level
/// above, are of two branches of one branched run. Compares the prefix
/// parameters.
fn parts_at(value: &dyn NestedValue, other: &dyn NestedValue) -> Option<usize> {
    let (mut value, mut other) = (value, other);
    for level in 0.. {
        if !value.continues(other) {
            return None;
        }
        if value.branch() != other.branch() {
            return Some(level);
        }
        (value, other) = (value.child()?, other.child()?);
    }
    None
}

/// `stack` without the entries that another above them, in the same branched
/// run, hides by being of another branch: a location's back stack holds the
/// page at `/`, say, which may be a branch of its own.
pub(super) fn of_one_branch<R: Routable, T: Borrow<R>>(stack: Vec<T>) -> Vec<T> {
    let stack = RetiredValues(stack);
    let hidden = hidden_in::<R, T>(&stack.0, &mut Vec::new());
    without(stack, hidden)
}

/// [`of_one_branch`] for what a Router opens with, where an entry may start a
/// run of its own.
pub(super) fn opening_of_one_branch<R: Routable>(
    stack: Vec<OpeningRoute<R>>,
) -> Vec<OpeningRoute<R>> {
    let mut stack = RetiredValues(stack);
    let mut starts: Vec<_> = stack.0.iter().map(|opening| opening.starts).collect();
    let hidden = hidden_in::<R, _>(&stack.0, &mut starts);
    for (opening, starts) in stack.0.iter_mut().zip(starts) {
        opening.starts = starts;
    }
    without(stack, hidden)
}

/// `stack` without the entries `hidden` marks; it is empty when there are none.
fn without<T>(mut stack: RetiredValues<T>, hidden: Vec<bool>) -> Vec<T> {
    if !hidden.contains(&true) {
        return std::mem::take(&mut stack.0);
    }
    let mut hidden = hidden.into_iter();
    let (left, kept) = std::mem::take(&mut stack.0)
        .into_iter()
        .partition(|_| hidden.next() == Some(true));
    let kept = RetiredValues::<T>(kept);
    drop(RetiredValues::<T>(left));
    let mut kept = kept;
    std::mem::take(&mut kept.0)
}

/// Which entries of `stack` [`of_one_branch`] takes out. Empty when no entry is
/// of a branched variant.
///
/// `starts` holds the depth at which each entry starts a run of its own;
/// a missing place reads as `None`. The start of a hidden entry moves to
/// the entry shown above it when that one is in the run it starts: it is the
/// bottom of what is left of the run.
fn hidden_in<R: Routable, T: Borrow<R>>(stack: &[T], starts: &mut Vec<Option<usize>>) -> Vec<bool> {
    if !stack
        .iter()
        .any(|route| is_branched(Borrow::<R>::borrow(route)))
    {
        return Vec::new();
    }
    starts.resize(stack.len(), None);
    let mut hidden = vec![false; stack.len()];
    // The place of the entry shown above.
    let mut above: Option<usize> = None;
    for place in (0..stack.len()).rev() {
        let route = |place: usize| -> &R { stack[place].borrow() };
        let parts = above.and_then(|above| {
            // The depth of the run that shows one branch of the two.
            let depth = parts_at(route(place), route(above))? + 1;
            let one_run = starts[above].is_none_or(|starts| depth < starts);
            one_run.then_some((above, depth))
        });
        let Some((above, depth)) = parts else {
            above = Some(place);
            continue;
        };
        hidden[place] = true;
        let shared = starts[place].take().filter(|starts| *starts <= depth);
        starts[above] = starts[above].into_iter().chain(shared).min();
    }
    hidden
}

/// How many of the runs of `near` an entry for `route` is of the same variants
/// and prefixes as, from the outermost in, and how many of those there
/// are down to the innermost branched one.
fn continued<R: Routable>(route: &R, near: &RouterEntry<R>) -> (usize, usize) {
    let (mut value, mut other): (&dyn NestedValue, &dyn NestedValue) = (route, &*near.route);
    let (mut all, mut branched) = (0, 0);
    for level in 1..=near.runs.len() {
        if !value.continues(other) {
            break;
        }
        all = level;
        if value.branch().is_some() {
            branched = level;
        }
        let (Some(child), Some(under)) = (value.child(), other.child()) else {
            break;
        };
        (value, other) = (child, under);
    }
    (all, branched)
}

impl<R: Routable> RouterShared<R> {
    /// The runs that an entry for `route`, placed on `next`, takes over from
    /// `leaving`, the entries the edit takes off the stack: those down to a
    /// branched one, whose shell stays whatever branch the entry is of. A run
    /// that `route` continues from the entry below it comes first, and one that
    /// `next` holds further down is not taken: a run is of consecutive entries.
    pub(super) fn taken_over(
        route: &R,
        next: &[RouterEntry<R>],
        leaving: &[RouterEntry<R>],
    ) -> RunPath {
        let mut taken = RunPath::new();
        if !is_branched(route) || leaving.is_empty() {
            return taken;
        }
        let below = next.last();
        let below = below.map_or(&[][..], |below| &below.runs[..continued(route, below).0]);
        // The topmost: its shell is the one on the screen.
        let mut looked: Option<&RunPath> = None;
        for near in leaving.iter().rev() {
            if looked.replace(&near.runs) == Some(&near.runs) {
                continue;
            }
            let runs = &near.runs[..continued(route, near).1];
            let free = runs
                .iter()
                .enumerate()
                .all(|(depth, run)| match below.get(depth) {
                    Some(below) => below == run,
                    None => !next.iter().any(|entry| entry.runs.contains(run)),
                });
            if free && runs.len() > taken.len() {
                taken = RunPath::from_slice(runs);
            }
        }
        taken
    }

    /// Whether an entry for `route` over `near` switches the branch of a run
    /// that holds both: one of the first `shared` runs of `near`. Runs no user
    /// code.
    pub(super) fn switches(route: &R, near: &RouterEntry<R>, shared: usize) -> bool {
        let (mut value, mut other): (&dyn NestedValue, &dyn NestedValue) = (route, &*near.route);
        for _ in 0..shared {
            if value.branch() != other.branch() {
                return true;
            }
            let (Some(child), Some(under)) = (value.child(), other.child()) else {
                return false;
            };
            (value, other) = (child, under);
        }
        false
    }

    /// The routes parked for the branch `route` goes to, when `route` is that
    /// branch's root and an edit places it on `next`, with the entries `leaving`
    /// taken off: what comes back in its place. Empty when `route` stands for
    /// itself. `between` are the routes the edit places under it.
    pub(super) fn returning_over(
        &self,
        route: &R,
        next: &[RouterEntry<R>],
        leaving: &[RouterEntry<R>],
        between: &[Rc<R>],
    ) -> RouterRetiredValues<Rc<R>> {
        let taken = Self::taken_over(route, next, leaving);
        let below = next.last().filter(|_| between.is_empty());
        let near = match below {
            // It continues every run it takes, and those of the entry below
            // inside them.
            Some(below) if continued(route, below).0 >= taken.len() => Some(below),
            _ if taken.is_empty() => None,
            // An entry under it that takes the run shows what the run does.
            _ => leaving
                .iter()
                .find(|near| near.runs.starts_with(&taken))
                .filter(|near| {
                    let takes = |under: &Rc<R>| continued(&**under, near).1 >= taken.len();
                    !between.iter().any(takes)
                }),
        };
        self.returning(route, near)
    }

    /// [`returning_over`](Self::returning_over) for a push of `route`, or for
    /// one that `replaces` the top entry.
    pub(super) fn returning_at_top(&self, route: &R, replaces: bool) -> RouterRetiredValues<Rc<R>> {
        if self.parked_entries.borrow().is_empty() {
            return RouterRetiredValues(Vec::new());
        }
        let entries = self.entries();
        let kept = entries.0.len().saturating_sub(usize::from(replaces));
        let (next, leaving) = entries.0.split_at(kept);
        self.returning_over(route, next, leaving, &[])
    }

    /// The routes parked for the branch `route` goes to from `near`, when
    /// `route` is that branch's root: what comes back in its place. Empty when
    /// `route` stands for itself.
    fn returning(&self, route: &R, near: Option<&RouterEntry<R>>) -> RouterRetiredValues<Rc<R>> {
        let none = RouterRetiredValues(Vec::new());
        if self.parked_entries.borrow().is_empty() {
            return none;
        }
        let Some((near, level)) =
            near.and_then(|near| Some((near, parts_at(route, &*near.route)?)))
        else {
            return none;
        };
        // The value of the branched run's child, a branch of it.
        let child_at = |route| {
            std::iter::successors(Some(route as &dyn NestedValue), |value| value.child())
                .nth(level + 1)
        };
        let Some(branch) = child_at(route) else {
            return none;
        };
        if !branch.child().is_some_and(NestedValue::is_root) {
            return none;
        }
        let run = near.runs[level];
        let parked: RouterRetiredValues<Rc<R>> = {
            let parked_entries = self.parked_entries.borrow();
            let entries = parked_entries.iter().find(|parked_entries| {
                parked_entries.branched == run
                    && Some(parked_entries.branch) == branch_of(route, level)
            });
            RouterRetiredValues(entries.map_or_else(Vec::new, |parked_entries| {
                let routes = parked_entries
                    .entries
                    .iter()
                    .map(|entry| Rc::clone(&entry.route));
                routes.collect()
            }))
        };
        // A branch whose prefix has parameters holds what is under another
        // value of them as well.
        let same = parked
            .0
            .last()
            .and_then(|top| child_at(&**top))
            .is_some_and(|top| branch.continues(top));
        // Compared last: the parameter's own code may have brought them back.
        let still = |run: &ParkedEntries<R>| {
            let held = run.entries.iter().map(|entry| Rc::as_ptr(&entry.route));
            held.eq(parked.0.iter().map(Rc::as_ptr))
        };
        if same && self.parked_entries.borrow().iter().any(still) {
            parked
        } else {
            none
        }
    }

    /// The entry parked with `route`, unless `next` has it back already, when one
    /// of `runs` is the branched run it is parked in.
    pub(super) fn parked_entry(
        &self,
        route: &Rc<R>,
        runs: &[RunKey],
        next: &[RouterEntry<R>],
    ) -> Option<RouterEntry<R>> {
        let parked_entries = self.parked_entries.borrow();
        let here = parked_entries
            .iter()
            .filter(|it| runs.contains(&it.branched));
        let mut entries = here.flat_map(|parked_entries| &parked_entries.entries);
        let back = |it: &&RouterEntry<R>| next.iter().any(|entry| entry.key == it.key);
        entries
            .find(|it| Rc::ptr_eq(&it.route, route) && !back(it))
            .cloned()
    }

    /// Take out of `next` the entries of a branch that the edit switches from,
    /// and out of `leaving`, entries it takes off the stack, those of a branch
    /// whose run it keeps on another one. Runs no user code.
    pub(super) fn park(
        next: &mut RouterRetiredValues<RouterEntry<R>>,
        leaving: &[RouterEntry<R>],
    ) -> Vec<ParkedEntries<R>> {
        if !next.0.iter().any(|entry| is_branched(&*entry.route)) {
            return Vec::new();
        }
        let shown: Vec<(RunKey, usize)> = {
            let mut shown = Vec::new();
            for entry in next.0.iter().rev() {
                for &run in &entry.runs {
                    if let Some(branch) = entry.branch_in(run)
                        && !shown.iter().any(|(of, _)| *of == run)
                    {
                        shown.push((run, branch));
                    }
                }
            }
            shown
        };
        // The outermost run that shows another branch parks the entry, with
        // the runs inside it.
        let hidden_in = |entry: &RouterEntry<R>| {
            entry.runs.iter().find_map(|&run| {
                let branch = entry.branch_in(run)?;
                shown
                    .iter()
                    .any(|&(of, shown)| of == run && shown != branch)
                    .then_some((run, branch))
            })
        };
        let mut parked_entries: Vec<ParkedEntries<R>> = Vec::new();
        let mut add = |(branched, branch), entry: &RouterEntry<R>| {
            let place = parked_entries
                .iter_mut()
                .find(|it| it.branched == branched && it.branch == branch);
            match place {
                Some(place) => place.entries.push(entry.clone()),
                None => parked_entries.push(ParkedEntries {
                    branched,
                    branch,
                    entries: vec![entry.clone()],
                }),
            }
        };
        for entry in leaving {
            if let Some(place) = hidden_in(entry) {
                add(place, entry);
            }
        }
        // A clone is the same entry, so what is dropped here runs no code.
        next.0.retain(|entry| match hidden_in(entry) {
            Some(place) => {
                add(place, entry);
                false
            }
            None => true,
        });
        parked_entries
    }

    /// Hold `parked_entries`, those an edit found hidden before it ran the code of its
    /// routes, which may have made edits: an entry one of them took off is not
    /// held, and one branch of a run is held once. Hands back what gives way.
    /// Runs no user code.
    pub(super) fn hold_parked(&self, parked_entries: Vec<ParkedEntries<R>>) -> Vec<RouterEntry<R>> {
        let stack = self.stack.borrow();
        let mut held = self.parked_entries.borrow_mut();
        let mut gone = Vec::new();
        for mut run in parked_entries {
            let live = stack.iter().chain(held.iter().flat_map(|it| &it.entries));
            let live: Vec<EntryKey> = live.map(|entry| entry.key).collect();
            let (kept, left) = run
                .entries
                .into_iter()
                .partition(|entry| live.contains(&entry.key));
            run.entries = kept;
            gone.extend::<Vec<_>>(left);
            if run.entries.is_empty() {
                continue;
            }
            let same =
                |it: &&mut ParkedEntries<R>| it.branched == run.branched && it.branch == run.branch;
            match held.iter_mut().find(same) {
                Some(place) => gone.extend(std::mem::replace(&mut place.entries, run.entries)),
                None => held.push(run),
            }
        }
        gone
    }

    /// Take out the parked entries whose branched run has left, and those of a
    /// branch its run shows now: they came back, or the edit replaced them.
    pub(super) fn take_unparked(&self) -> Vec<RouterEntry<R>> {
        let mut parked_entries = self.parked_entries.borrow_mut();
        if parked_entries.is_empty() {
            return Vec::new();
        }
        let stack = self.stack.borrow();
        let mut waiting = std::mem::take(&mut *parked_entries);
        let mut left = Vec::new();
        // The runs inside a parked run are held by it, so it is placed first.
        loop {
            let before = waiting.len();
            for run in std::mem::take(&mut waiting) {
                let shown = stack
                    .iter()
                    .rev()
                    .find(|entry| entry.runs.contains(&run.branched))
                    .or_else(|| {
                        let holds = parked_entries
                            .iter()
                            .find(|outer| outer.holds(run.branched))?;
                        let mut entries = holds.entries.iter().rev();
                        entries.find(|entry| entry.runs.contains(&run.branched))
                    });
                match shown.map(|entry| entry.branch_in(run.branched)) {
                    Some(branch) if branch == Some(run.branch) => left.extend(run.entries),
                    Some(_) => parked_entries.push(run),
                    None => waiting.push(run),
                }
            }
            if waiting.is_empty() || waiting.len() == before {
                break;
            }
        }
        left.extend(waiting.into_iter().flat_map(|run| run.entries));
        left
    }

    /// The entries of `run`, bottom to top: those on the stack, else those
    /// parked with it.
    pub(super) fn entries_in(&self, run: RunKey) -> Vec<RouterEntry<R>> {
        let held = |entry: &&RouterEntry<R>| entry.runs.contains(&run);
        let stack = self.stack.borrow();
        let on_stack: Vec<RouterEntry<R>> = stack.iter().filter(held).cloned().collect();
        if !on_stack.is_empty() {
            return on_stack;
        }
        let parked_entries = self.parked_entries.borrow();
        let holds = parked_entries
            .iter()
            .find(|parked_entries| parked_entries.holds(run));
        let entries = holds.map_or(&[][..], |parked_entries| &parked_entries.entries[..]);
        entries.iter().filter(held).cloned().collect()
    }

    /// Whether `run` is one a parked branch holds.
    pub(super) fn is_parked(&self, run: RunKey) -> bool {
        self.parked_entries
            .borrow()
            .iter()
            .any(|parked_entries| parked_entries.holds(run))
    }
}

/// The branch `route` is of at `level`. Runs no user code.
pub(super) fn branch_of<R: Routable>(route: &R, level: usize) -> Option<usize> {
    std::iter::successors(Some(route as &dyn NestedValue), |value| value.child())
        .nth(level)?
        .branch()
}

/// Whether `route` and `other`, placed one on the other, are in one run at each
/// of the first `depth` levels. Compares the prefix parameters.
pub(super) fn in_one_run<R: Routable>(route: &R, other: &R, depth: usize) -> bool {
    let mut values: Option<(&dyn NestedValue, &dyn NestedValue)> = Some((route, other));
    (0..depth).all(|_| {
        let Some((value, other)) = values.filter(|(value, other)| value.continues(*other)) else {
            return false;
        };
        values = value.child().zip(other.child());
        true
    })
}

/// How the entries of one level stand, as a Router that opens on them places
/// them: without those [`of_one_branch`] takes out. Read once for all the
/// runs parked in the level, since the read goes over every entry.
pub(super) struct PlacedLevel {
    /// The depth at which each entry starts a run of its own.
    starts: Vec<Option<usize>>,
    /// Which entries the Router does not open; empty when none is of a branched
    /// variant.
    hidden: Vec<bool>,
}

impl PlacedLevel {
    pub(super) fn of<R: Routable>(routes: &[R], starts: &RunStarts) -> Self {
        let mut starts = starts.by_place(routes.len());
        let hidden = hidden_in::<R, R>(routes, &mut starts);
        Self { starts, hidden }
    }

    /// Where in `routes`, those this was read of, the run of a branched variant
    /// at `depth` is whose bottom entry is the one `at`. It may span entries the
    /// Router does not open. `None` when none starts there.
    pub(super) fn branched_run<R: Routable>(
        &self,
        routes: &[R],
        at: usize,
        depth: usize,
    ) -> Option<Range<usize>> {
        let bottom = routes.get(at)?;
        branch_of(bottom, depth.checked_sub(1)?)?;
        let shown = |places: Range<usize>| places.filter(|place| !self.hidden[*place]);
        let continues = |below: usize, place: usize| {
            self.starts[place].is_none_or(|starts| depth < starts)
                && in_one_run(&routes[place], &routes[below], depth)
        };
        let below = shown(0..at).next_back();
        if self.hidden[at] || below.is_some_and(|below| continues(below, at)) {
            return None;
        }
        let mut last = at;
        for place in shown(at + 1..routes.len()) {
            if !continues(last, place) {
                break;
            }
            last = place;
        }
        Some(at..last + 1)
    }
}
