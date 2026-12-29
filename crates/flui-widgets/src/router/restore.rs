//! [`Restore`]: the state a [`Router`](super::Router) opens on instead of its
//! floor (ADR-0443 §4).

use std::cell::OnceCell;
use std::ops::Range;

use super::opening::Opening;
use super::parked::{PlacedLevel, branch_of, in_one_run};
use super::routable::Routable;
use super::router::{clone_routes, paths};
use crate::support::retirement::RetiredValues;

/// A saved stack for [`Router::restore`](super::Router::restore) to open on:
/// what [`RouterHandle::save`](super::RouterHandle::save) reads.
///
/// An application writes its [`stack`](Self::stack), its
/// [`run_starts`](Self::run_starts) and what is [`parked`](Self::parked) in a
/// form of its own, and reads them back as untrusted input: a path
/// may no longer parse, or name what is gone. What it does then is its choice;
/// a stack with one page missing reads oddly, so an empty one, which opens the
/// floor, is the safe one.
///
/// ```
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{ParkedRun, Restore, Routable, Router, RunStart};
/// fn reopened<R: Routable>(
///     floor: R,
///     stack: Vec<R>,
///     run_starts: Vec<RunStart>,
///     parked: Vec<ParkedRun<R>>,
/// ) -> Router<R> {
///     let mut restore = Restore::new(stack);
///     for start in run_starts {
///         // Two runs that no longer fit the application open as one.
///         let _refused = restore.start_run(start);
///     }
///     for run in parked {
///         // A tab that no longer fits the application opens on its root.
///         let _refused = restore.park(run);
///     }
///     Router::new(floor, |_route, _ctx| Text::new("a page").into_view().boxed())
///         .restore(restore)
/// }
/// ```
pub struct Restore<R>(SavedLevel<R>);

/// The routes of one level with the runs that start in them and what is parked
/// there: what a [`Restore`] and a [`ParkedRun`] both hold.
pub(super) struct SavedLevel<R> {
    pub(super) routes: RetiredValues<R>,
    pub(super) starts: RunStarts,
    pub(super) parked: RetiredValues<ParkedRun<R>>,
    /// How the entries stand, once a run was looked for among them. Read before
    /// the last start went in, it is of no more use.
    pub(super) placed: OnceCell<PlacedLevel>,
}

impl<R: Routable> SavedLevel<R> {
    fn new(routes: Vec<R>) -> Self {
        Self {
            routes: RetiredValues(routes),
            starts: RunStarts::default(),
            parked: RetiredValues(Vec::new()),
            placed: OnceCell::new(),
        }
    }

    /// Hold `start`, in a level whose routes are in one run at each of the first
    /// `above` depths.
    fn start_run(&mut self, start: RunStart, above: usize) -> Result<(), RunStartError> {
        let RunStart { at, depth } = start;
        if !self.parked.0.is_empty() {
            return Err(RunStartError::AfterPark);
        }
        let routes = &self.routes.0;
        let below = at.checked_sub(1).and_then(|below| routes.get(below));
        let one_run = depth > above
            && below
                .zip(routes.get(at))
                .is_some_and(|(below, route)| in_one_run(route, below, depth));
        if !one_run {
            return Err(RunStartError::NotOneRun { at, depth });
        }
        self.starts.insert(start)?;
        self.placed = OnceCell::new();
        Ok(())
    }

    /// Where the run of a branched variant at `depth` is whose bottom entry is the
    /// one `at`, as [`PlacedLevel::branched_run`] finds it.
    pub(super) fn branched_run(&self, at: usize, depth: usize) -> Option<Range<usize>> {
        let routes = &self.routes.0;
        let placed = if let Some(placed) = self.placed.get() {
            placed
        } else {
            // The prefixes print here, which is user code: outside the cell.
            let placed = PlacedLevel::of(routes, &self.starts);
            self.placed.get_or_init(|| placed)
        };
        placed.branched_run(routes, at, depth)
    }
}

impl<R: Routable> Clone for SavedLevel<R> {
    fn clone(&self) -> Self {
        let mut level = Self::new(clone_routes(self.routes.0.iter()));
        level.starts = self.starts.clone();
        level.parked.0.extend(self.parked.0.iter().cloned());
        level
    }
}

impl<R: Routable> Restore<R> {
    /// Open on `stack`, bottom to top. An empty one restores nothing: the router
    /// opens as it would without it.
    #[must_use]
    pub fn new(stack: Vec<R>) -> Self {
        Self(SavedLevel::new(stack))
    }

    pub(super) fn saved(level: SavedLevel<R>) -> Self {
        Self(level)
    }

    /// Open the entry `start` names, and those above it, in a run of their own,
    /// although the routes read as one run with those below. The starts of a
    /// stack go in before what is parked in it, whose place they decide, in any
    /// order among themselves.
    ///
    /// # Errors
    ///
    /// A [`RunStartError`]; the rest of the restore stands. Two runs with no start
    /// between them open as one, which shows one branch of a branched variant: the
    /// entries of another are not opened.
    pub fn start_run(&mut self, start: RunStart) -> Result<(), RunStartError> {
        self.0.start_run(start, 0)
    }

    /// Attach the stack of a branch that is not shown to the run of a
    /// `#[nest("…", branches)]` variant whose bottom entry is
    /// `stack[run.at()]`, with what is parked inside it. An entry the Router
    /// does not open, since one above it is of another branch of its run, is
    /// the bottom of none.
    ///
    /// The guard is asked about these entries as the router opens, once it has
    /// admitted the stack, and a run is cut below the first it does not admit.
    /// It is asked again as the branch comes back, and by a
    /// [`recheck`](super::RouterHandle::recheck). A run leaves with the branched
    /// run it is attached to: when the guard admits no entry of that one, and
    /// when it redirects the stack, which opens elsewhere.
    ///
    /// # Errors
    ///
    /// A [`ParkedRunError`]; `run` is dropped, and the rest of the restore
    /// stands.
    pub fn park(&mut self, run: ParkedRun<R>) -> Result<(), ParkedRunError> {
        attach(&mut self.0, 0, run)
    }

    /// The stack to open on, bottom to top.
    #[must_use]
    pub fn stack(&self) -> &[R] {
        &self.0.routes.0
    }

    /// Where in the stack a run starts that the routes alone do not show, bottom
    /// to top: a page dismissed from between two runs of one variant and prefix,
    /// say, leaves them side by side. What is parked is placed by these, so an
    /// application saves them with it.
    #[must_use]
    pub fn run_starts(&self) -> &[RunStart] {
        &self.0.starts.0
    }

    /// The stacks of the branches that the runs of the stack do not show, each
    /// with those parked inside it.
    #[must_use]
    pub fn parked(&self) -> &[ParkedRun<R>] {
        &self.0.parked.0
    }

    /// What the Router opens with.
    pub(super) fn opening(&self) -> Opening<R> {
        Opening::restored(&self.0)
    }
}

impl<R: Routable> Clone for Restore<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R: Routable> std::fmt::Debug for Restore<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restore")
            .field("stack", &paths(self.stack().iter()))
            .field("run_starts", &self.run_starts())
            .field("parked", &self.parked())
            .finish()
    }
}

/// Where a run starts although its entries continue those of the run below:
/// the same `#[nest]` variants with the same prefixes. A page dismissed from
/// between two such runs leaves them side by side, each with its shell and,
/// of a branched variant, its tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunStart {
    at: usize,
    depth: usize,
}

impl RunStart {
    /// The entry `at`, counted from the bottom, starts a run of its own of depth
    /// `depth`, and of every depth below that. What does not fit is refused by
    /// [`Restore::start_run`] and [`ParkedRun::start_run`].
    #[must_use]
    pub const fn new(at: usize, depth: usize) -> Self {
        Self { at, depth }
    }

    /// The place of the entry in its stack.
    #[must_use]
    pub const fn at(&self) -> usize {
        self.at
    }

    /// How many `#[nest]` variants hold an entry of the run, its own included:
    /// 1 for a variant of the router's own type.
    #[must_use]
    pub const fn depth(&self) -> usize {
        self.depth
    }
}

/// The run starts of one level, in the order of their entries, one for each at
/// most.
#[derive(Debug, Clone, Default)]
pub(super) struct RunStarts(Vec<RunStart>);

impl RunStarts {
    /// `starts`, in the order of their entries.
    pub(super) fn in_order(starts: Vec<RunStart>) -> Self {
        debug_assert!(starts.is_sorted_by(|one, next| one.at < next.at));
        Self(starts)
    }

    fn insert(&mut self, start: RunStart) -> Result<(), RunStartError> {
        match self.0.binary_search_by_key(&start.at, |held| held.at) {
            Ok(_) => Err(RunStartError::Started { at: start.at }),
            Err(place) => {
                self.0.insert(place, start);
                Ok(())
            }
        }
    }

    /// For each of `count` entries, the depth at which it starts a run of its
    /// own.
    pub(super) fn by_place(&self, count: usize) -> Vec<Option<usize>> {
        let mut starts = vec![None; count];
        for start in &self.0 {
            starts[start.at] = Some(start.depth);
        }
        starts
    }
}

/// Why [`Restore::start_run`] or [`ParkedRun::start_run`] refused a start.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RunStartError {
    /// The entry `at` and the one below it are not in one run of `depth`, deeper
    /// than the parked run they are in, so there is nothing to part.
    #[error("entry {at} is in no run of depth {depth} with the entry below it")]
    NotOneRun {
        /// The start's `at`.
        at: usize,
        /// The start's `depth`.
        depth: usize,
    },
    /// Another start names the entry.
    #[error("entry {at} starts a run already")]
    Started {
        /// The start's `at`.
        at: usize,
    },
    /// A run is parked already, in a place that was read without this start.
    #[error("a run start goes in before what is parked")]
    AfterPark,
}

/// The stack of one branch of a `#[nest("…", branches)]` variant that shows
/// another: what [`Restore::parked`] reads and [`Restore::park`] takes.
///
/// It names the run of the branched variant by its **parent**, the sequence of
/// entries that run is in: the stack, or the entries of the parked run this one
/// is inside.
pub struct ParkedRun<R> {
    at: usize,
    depth: usize,
    holds: SavedLevel<R>,
}

impl<R: Routable> ParkedRun<R> {
    /// `entries`, bottom to top, parked in the branched run of depth `depth`
    /// whose bottom entry is the parent's entry `at`. What does not fit is
    /// refused where the run is attached.
    #[must_use]
    pub fn new(at: usize, depth: usize, entries: Vec<R>) -> Self {
        Self::saved(at, depth, SavedLevel::new(entries))
    }

    pub(super) fn saved(at: usize, depth: usize, holds: SavedLevel<R>) -> Self {
        Self { at, depth, holds }
    }

    /// [`Restore::start_run`] for the entries of this run: `start` names one of
    /// them, in a run deeper than the branched one.
    ///
    /// # Errors
    ///
    /// As [`Restore::start_run`].
    pub fn start_run(&mut self, start: RunStart) -> Result<(), RunStartError> {
        self.holds.start_run(start, self.depth)
    }

    /// Attach a run parked inside this one: the bottom entry of its branched
    /// run, which is deeper than this one's, is `entries()[run.at()]`.
    ///
    /// # Errors
    ///
    /// As [`Restore::park`].
    pub fn park(&mut self, run: Self) -> Result<(), ParkedRunError> {
        attach(&mut self.holds, self.depth, run)
    }

    /// Where in the parent the bottom entry of the branched run is.
    #[must_use]
    pub fn at(&self) -> usize {
        self.at
    }

    /// How many `#[nest]` variants hold an entry of the branched run, down to
    /// the branched one: 1 for a branched variant of the router's own type. One
    /// entry can be the bottom of a branched run at each of its levels.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The entries, bottom to top.
    #[must_use]
    pub fn entries(&self) -> &[R] {
        &self.holds.routes.0
    }

    /// [`Restore::run_starts`] among the entries.
    #[must_use]
    pub fn run_starts(&self) -> &[RunStart] {
        &self.holds.starts.0
    }

    /// The runs parked inside this one.
    #[must_use]
    pub fn parked(&self) -> &[Self] {
        &self.holds.parked.0
    }

    pub(super) fn holds(&self) -> &SavedLevel<R> {
        &self.holds
    }
}

impl<R: Routable> Clone for ParkedRun<R> {
    fn clone(&self) -> Self {
        Self::saved(self.at, self.depth, self.holds.clone())
    }
}

impl<R: Routable> std::fmt::Debug for ParkedRun<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParkedRun")
            .field("at", &self.at)
            .field("depth", &self.depth)
            .field("entries", &paths(self.holds.routes.0.iter()))
            .field("run_starts", &self.run_starts())
            .field("parked", &self.parked())
            .finish()
    }
}

/// Why [`Restore::park`] or [`ParkedRun::park`] refused a run.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParkedRunError {
    /// No run of a branched variant at `depth`, deeper than the parent's own,
    /// starts at the parent's entry `at`.
    #[error("no branched run of depth {depth} starts at entry {at}")]
    NoBranchedRun {
        /// The parked run's `at`.
        at: usize,
        /// The parked run's `depth`.
        depth: usize,
    },
    /// The parked run has no entry.
    #[error("a parked run has no entry")]
    Empty,
    /// An entry is not of the branched run, or not of the first one's branch.
    #[error("entry {index} of a parked run is of another run or branch")]
    MixedRun {
        /// Its place among the entries.
        index: usize,
    },
    /// The parent shows this branch.
    #[error("branch {branch} is the one shown")]
    ActiveBranch {
        /// The branch, in the order the child type declares them.
        branch: usize,
    },
    /// A run is already parked for this branch.
    #[error("branch {branch} is parked already")]
    BranchParked {
        /// The branch, in the order the child type declares them.
        branch: usize,
    },
}

/// Hold `run` among `parked`, those of `parent`, whose entries are in a
/// branched run of depth `above`, 0 for the stack.
fn attach<R: Routable>(
    level: &mut SavedLevel<R>,
    above: usize,
    run: ParkedRun<R>,
) -> Result<(), ParkedRunError> {
    let (at, depth) = (run.at, run.depth);
    let parent = &level.routes.0;
    let holds = (depth > above)
        .then(|| level.branched_run(at, depth))
        .flatten()
        .ok_or(ParkedRunError::NoBranchedRun { at, depth })?;
    let branch = |route: &R| branch_of(route, depth - 1);
    let first = run.entries().first().ok_or(ParkedRunError::Empty)?;
    let parks = branch(first).ok_or(ParkedRunError::MixedRun { index: 0 })?;
    let fits =
        |entry: &R| branch(entry) == Some(parks) && in_one_run(entry, &parent[holds.start], depth);
    if let Some(index) = run.entries().iter().position(|entry| !fits(entry)) {
        return Err(ParkedRunError::MixedRun { index });
    }
    if branch(&parent[holds.end - 1]) == Some(parks) {
        return Err(ParkedRunError::ActiveBranch { branch: parks });
    }
    let beside = |held: &&ParkedRun<R>| held.at == at && held.depth == depth;
    if level
        .parked
        .0
        .iter()
        .filter(beside)
        .any(|held| held.entries().first().and_then(branch) == Some(parks))
    {
        return Err(ParkedRunError::BranchParked { branch: parks });
    }
    level.parked.0.push(run);
    Ok(())
}
