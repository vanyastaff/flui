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

use super::level::{NestedValue, RouteValue};
use super::opening::OpeningRoute;
use super::restore::{ParkedRun, RunStart, RunStarts, SavedLevel};
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared};
use super::run::{EntryKey, RunKey, RunPath, Shown};
use crate::support::retirement::RetiredValues;

/// The entries of one branch that its branched run does not show, bottom to
/// top. Each holds the runs it held on the stack.
pub(super) struct Parked<R> {
    /// The run whose shell shows another branch.
    pub(super) branched: RunKey,
    /// Which branch of it these are of.
    pub(super) branch: usize,
    pub(super) entries: Vec<RouterEntry<R>>,
}

impl<R> Parked<R> {
    /// Whether `run` is a run these entries are in below the branched one: the
    /// runs above it, and it, hold the entries of the branch shown too.
    pub(super) fn holds(&self, run: RunKey) -> bool {
        self.entries.iter().any(|entry| {
            let place = |of: RunKey| entry.runs.iter().position(|held| *held == of);
            place(run) > place(self.branched)
        })
    }

    /// Whether what `shown` stands for came to be out of sight with this
    /// branch, and not with one inside it.
    pub(super) fn keeps(&self, shown: Shown) -> bool {
        match shown {
            Shown::Entry(key) => self.entries.iter().any(|entry| entry.key == key),
            Shown::Shell(run) => self.holds(run),
            Shown::Blank => false,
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
/// above, are of two branches of one branched run. Prints the prefixes that
/// have parameters.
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
    let hidden = hidden_in::<R, T>(&stack.0, &|_| None);
    without(stack, hidden)
}

/// [`of_one_branch`] for what a Router opens with, where an entry may start a
/// run of its own. The first entry left above a start that goes takes it over.
pub(super) fn opening_of_one_branch<R: Routable>(
    stack: Vec<OpeningRoute<R>>,
) -> Vec<OpeningRoute<R>> {
    let mut stack = RetiredValues(stack);
    let hidden = hidden_in::<R, _>(&stack.0, &|place| stack.0[place].starts);
    let mut over = None;
    for (opening, hidden) in stack.0.iter_mut().zip(&hidden) {
        let starts = outermost(over, opening.starts);
        over = starts.filter(|_| *hidden);
        opening.starts = starts;
    }
    without(stack, hidden)
}

/// The smaller of two depths a run starts at.
fn outermost(one: Option<usize>, other: Option<usize>) -> Option<usize> {
    one.into_iter().chain(other).min()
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
/// of a branched variant. `starts` answers the depth at which the entry at a
/// place starts a run of its own.
fn hidden_in<R: Routable, T: Borrow<R>>(
    stack: &[T],
    starts: &dyn Fn(usize) -> Option<usize>,
) -> Vec<bool> {
    if !stack
        .iter()
        .any(|route| is_branched(Borrow::<R>::borrow(route)))
    {
        return Vec::new();
    }
    let mut hidden = vec![false; stack.len()];
    let mut above: Option<&R> = None;
    // The depth from which `above` is in runs of its own.
    let mut apart: Option<usize> = None;
    for (place, route) in stack.iter().enumerate().rev() {
        let route: &R = route.borrow();
        let parts = above.and_then(|above| parts_at(route, above));
        hidden[place] = parts.is_some_and(|level| apart.is_none_or(|apart| level + 1 < apart));
        if hidden[place] {
            apart = outermost(apart, starts(place));
        } else {
            above = Some(route);
            apart = starts(place);
        }
    }
    hidden
}

/// How many of the runs of `near` an entry for `route` is of the same variants
/// and printed prefixes as, from the outermost in, and how many of those there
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
        if self.parked.borrow().is_empty() {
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
        if self.parked.borrow().is_empty() {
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
            let parked = self.parked.borrow();
            let entries = parked.iter().find(|parked| {
                parked.branched == run && Some(parked.branch) == branch_of(route, level)
            });
            RouterRetiredValues(entries.map_or_else(Vec::new, |parked| {
                let routes = parked.entries.iter().map(|entry| Rc::clone(&entry.route));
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
        // Printed last: the prefix's own code may have brought them back.
        let still = |run: &Parked<R>| {
            let held = run.entries.iter().map(|entry| Rc::as_ptr(&entry.route));
            held.eq(parked.0.iter().map(Rc::as_ptr))
        };
        if same && self.parked.borrow().iter().any(still) {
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
        let parked = self.parked.borrow();
        let here = parked.iter().filter(|it| runs.contains(&it.branched));
        let mut entries = here.flat_map(|parked| &parked.entries);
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
    ) -> Vec<Parked<R>> {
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
        let mut parked: Vec<Parked<R>> = Vec::new();
        let mut add = |(branched, branch), entry: &RouterEntry<R>| {
            let place = parked
                .iter_mut()
                .find(|it| it.branched == branched && it.branch == branch);
            match place {
                Some(place) => place.entries.push(entry.clone()),
                None => parked.push(Parked {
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
        parked
    }

    /// Hold `parked`, those an edit found hidden before it ran the code of its
    /// routes, which may have made edits: an entry one of them took off is not
    /// held, and one branch of a run is held once. Hands back what gives way.
    /// Runs no user code.
    pub(super) fn hold_parked(&self, parked: Vec<Parked<R>>) -> Vec<RouterEntry<R>> {
        let stack = self.stack.borrow();
        let mut held = self.parked.borrow_mut();
        let mut gone = Vec::new();
        for mut run in parked {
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
            let same = |it: &&mut Parked<R>| it.branched == run.branched && it.branch == run.branch;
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
        let mut parked = self.parked.borrow_mut();
        if parked.is_empty() {
            return Vec::new();
        }
        let stack = self.stack.borrow();
        let mut waiting = std::mem::take(&mut *parked);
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
                        let holds = parked.iter().find(|outer| outer.holds(run.branched))?;
                        let mut entries = holds.entries.iter().rev();
                        entries.find(|entry| entry.runs.contains(&run.branched))
                    });
                match shown.map(|entry| entry.branch_in(run.branched)) {
                    Some(branch) if branch == Some(run.branch) => left.extend(run.entries),
                    Some(_) => parked.push(run),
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
        let parked = self.parked.borrow();
        let holds = parked.iter().find(|parked| parked.holds(run));
        let entries = holds.map_or(&[][..], |parked| &parked.entries[..]);
        entries.iter().filter(held).cloned().collect()
    }

    /// Whether `run` is one a parked branch holds.
    pub(super) fn is_parked(&self, run: RunKey) -> bool {
        self.parked.borrow().iter().any(|parked| parked.holds(run))
    }
}

/// The branch `route` is of at `level`. Runs no user code.
pub(super) fn branch_of<R: Routable>(route: &R, level: usize) -> Option<usize> {
    std::iter::successors(Some(route as &dyn NestedValue), |value| value.child())
        .nth(level)?
        .branch()
}

/// Whether `route` and `other`, placed one on the other, are in one run at each
/// of the first `depth` levels. Prints the prefixes that have parameters.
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

/// Where in `routes`, bottom to top, the run of a branched variant at `depth`
/// is whose bottom entry is the one `at`, as a Router that opens on them, with
/// `starts` among them, places it: without the entries [`of_one_branch`] takes
/// out, which the answer may span. `None` when none starts there.
pub(super) fn branched_run<R: Routable>(
    routes: &[R],
    starts: &RunStarts,
    at: usize,
    depth: usize,
) -> Option<Range<usize>> {
    let bottom = routes.get(at)?;
    branch_of(bottom, depth.checked_sub(1)?)?;
    let hidden = hidden_in::<R, R>(routes, &|place| starts.at(place));
    if hidden[at] {
        return None;
    }
    let shown = |places: Range<usize>| places.filter(|place| !hidden[*place]);
    // Whether the entry at `place` is in one run with the shown one `below` it.
    let continues = |below: usize, place: usize| {
        let apart = (below + 1..=place).filter_map(|place| starts.at(place));
        apart.min().is_none_or(|apart| apart > depth)
            && in_one_run(&routes[place], &routes[below], depth)
    };
    if shown(0..at)
        .next_back()
        .is_some_and(|below| continues(below, at))
    {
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

/// The routes of a level, bottom to top, with what is parked in their runs, as
/// a handle of any level reads it: see [`Restore`](super::Restore). Read whole before user code
/// runs, so the parts are of one moment.
pub(super) struct LevelRoutes {
    routes: RetiredValues<RouteValue>,
    /// Where an entry is in another run than the entry below it, at the
    /// outermost depth both are in one.
    changes: Vec<RunStart>,
    parked: Vec<ParkedRoutes>,
}

/// What is parked in one branched run of a level: see [`ParkedRun`].
struct ParkedRoutes {
    at: usize,
    depth: usize,
    holds: LevelRoutes,
}

impl LevelRoutes {
    /// A level that holds nothing.
    pub(super) const fn empty() -> Self {
        Self {
            routes: RetiredValues(Vec::new()),
            changes: Vec::new(),
            parked: Vec::new(),
        }
    }

    /// `entries`, with what of `parked` is parked in their runs below the first
    /// `above`, each with what is parked inside it. Runs no user code.
    fn of<R: Routable>(parked: &[Parked<R>], entries: &[RouterEntry<R>], above: usize) -> Self {
        let place = |run: &Parked<R>| {
            let in_run =
                |entry: &RouterEntry<R>| entry.runs.iter().position(|held| *held == run.branched);
            let places = entries.iter().map(in_run).enumerate();
            let (at, level) = { places }.find_map(|(at, level)| Some((at, level?)))?;
            let depth = level + 1;
            (depth > above).then(|| ParkedRoutes {
                at,
                depth,
                holds: Self::of(parked, &run.entries, depth),
            })
        };
        let change = |(below, pair): (usize, &[RouterEntry<R>])| {
            let mut held = pair[0].runs.iter().zip(&pair[1].runs);
            let level = held.position(|(below, run)| below != run)?;
            Some(RunStart::new(below + 1, level + 1))
        };
        let route = |entry: &RouterEntry<R>| Rc::clone(&entry.route) as RouteValue;
        Self {
            routes: RetiredValues(entries.iter().map(route).collect()),
            changes: entries.windows(2).enumerate().filter_map(change).collect(),
            parked: parked.iter().filter_map(place).collect(),
        }
    }

    /// This as a level `above` levels down the Router's type, whose value in a
    /// route `value` copies, names it: its routes, the starts among them that
    /// the routes alone do not show, and what is parked in it.
    pub(super) fn read<C: Routable>(
        self,
        above: usize,
        value: &dyn Fn(&RouteValue) -> C,
    ) -> SavedLevel<C> {
        let mut routes = RetiredValues(Vec::with_capacity(self.routes.0.len()));
        for route in &self.routes.0 {
            routes.0.push(value(route));
        }
        let mut starts = Vec::new();
        for change in self.changes {
            let at = change.at();
            let depth = change.depth() - above;
            // Of another variant or prefix, it starts a run in any case.
            if in_one_run(&routes.0[at], &routes.0[at - 1], depth) {
                starts.push(RunStart::new(at, depth));
            }
        }
        let read = |run: ParkedRoutes| {
            ParkedRun::saved(run.at, run.depth - above, run.holds.read(above, value))
        };
        SavedLevel {
            parked: RetiredValues(self.parked.into_iter().map(read).collect()),
            routes,
            starts: RunStarts::in_order(starts),
        }
    }
}

impl<R: Routable> RouterShared<R> {
    /// The stack, or the entries of `run`, with what is parked in the runs
    /// inside, and the depth of `run`: 0 for the stack.
    pub(super) fn level_routes(&self, run: Option<RunKey>) -> (LevelRoutes, usize) {
        let entries = match run {
            Some(run) => RouterRetiredValues(self.entries_in(run)),
            None => self.entries(),
        };
        let above = run.and_then(|run| {
            let runs = &entries.0.first()?.runs;
            Some(runs.iter().position(|held| *held == run)? + 1)
        });
        let above = above.unwrap_or(0);
        let level = LevelRoutes::of(&self.parked.borrow(), &entries.0, above);
        (level, above)
    }
}
