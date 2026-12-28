//! [`Restore`]: the state a [`Router`](super::Router) opens on instead of its
//! floor (ADR-0443 §4).

use super::opening::Opening;
use super::parked::{branch_of, branched_run, in_one_run};
use super::routable::Routable;
use super::router::{clone_routes, paths};
use crate::support::retirement::RetiredValues;

/// A saved stack for [`Router::restore`](super::Router::restore) to open on.
///
/// An application saves what [`RouterHandle::stack`](super::RouterHandle::stack)
/// and [`RouterHandle::parked`](super::RouterHandle::parked) read, in a form of
/// its own, and reads it back as untrusted input: a path
/// may no longer parse, or name what is gone. What it does then is its choice;
/// a stack with one page missing reads oddly, so an empty one, which opens the
/// floor, is the safe one.
///
/// ```
/// # use flui_widgets::prelude::*; use flui_widgets::{ParkedRun, Restore, Routable, Router};
/// fn reopened<R: Routable>(floor: R, saved: Vec<R>, parked: Vec<ParkedRun<R>>) -> Router<R> {
///     let mut restore = Restore::new(saved);
///     for run in parked {
///         // A tab that no longer fits the application opens on its root.
///         let _refused = restore.park(run);
///     }
///     Router::new(floor, |_route, _ctx| Text::new("a page").into_view().boxed())
///         .restore(restore)
/// }
/// ```
pub struct Restore<R> {
    stack: RetiredValues<R>,
    parked: RetiredValues<ParkedRun<R>>,
}

impl<R: Routable> Restore<R> {
    /// Open on `stack`, bottom to top. An empty one restores nothing: the router
    /// opens as it would without it.
    #[must_use]
    pub fn new(stack: Vec<R>) -> Self {
        Self {
            stack: RetiredValues(stack),
            parked: RetiredValues(Vec::new()),
        }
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
        attach(&self.stack.0, 0, &mut self.parked.0, run)
    }

    /// The stack to open on, bottom to top.
    pub(super) fn stack(&self) -> &[R] {
        &self.stack.0
    }

    /// What the Router opens with.
    pub(super) fn opening(&self) -> Opening<R> {
        Opening::restored(self.stack(), &self.parked.0)
    }
}

impl<R: Routable> Clone for Restore<R> {
    fn clone(&self) -> Self {
        let mut restore = Self::new(clone_routes(self.stack().iter()));
        restore.parked.0.extend(self.parked.0.iter().cloned());
        restore
    }
}

impl<R: Routable> std::fmt::Debug for Restore<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restore")
            .field("stack", &paths(self.stack().iter()))
            .field("parked", &self.parked.0)
            .finish()
    }
}

/// The stack of one branch of a `#[nest("…", branches)]` variant that shows
/// another: what [`RouterHandle::parked`](super::RouterHandle::parked) reads and
/// [`Restore::park`] takes.
///
/// It names the run of the branched variant by its **parent**, the sequence of
/// entries that run is in: the stack, or the entries of the parked run this one
/// is inside.
pub struct ParkedRun<R> {
    at: usize,
    depth: usize,
    entries: RetiredValues<R>,
    parked: RetiredValues<Self>,
}

impl<R: Routable> ParkedRun<R> {
    /// `entries`, bottom to top, parked in the branched run of depth `depth`
    /// whose bottom entry is the parent's entry `at`. What does not fit is
    /// refused where the run is attached.
    #[must_use]
    pub fn new(at: usize, depth: usize, entries: Vec<R>) -> Self {
        Self {
            at,
            depth,
            entries: RetiredValues(entries),
            parked: RetiredValues(Vec::new()),
        }
    }

    /// Attach a run parked inside this one: the bottom entry of its branched
    /// run, which is deeper than this one's, is `entries()[run.at()]`.
    ///
    /// # Errors
    ///
    /// As [`Restore::park`].
    pub fn park(&mut self, run: Self) -> Result<(), ParkedRunError> {
        attach(&self.entries.0, self.depth, &mut self.parked.0, run)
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
        &self.entries.0
    }

    /// The runs parked inside this one.
    #[must_use]
    pub fn parked(&self) -> &[Self] {
        &self.parked.0
    }

    /// Hold `parked`, read off a Router, inside this one.
    pub(super) fn holding(mut self, parked: Vec<Self>) -> Self {
        self.parked.0 = parked;
        self
    }
}

impl<R: Routable> Clone for ParkedRun<R> {
    fn clone(&self) -> Self {
        let entries = clone_routes(self.entries().iter());
        let mut run = Self::new(self.at, self.depth, entries);
        run.parked.0.extend(self.parked().iter().cloned());
        run
    }
}

impl<R: Routable> std::fmt::Debug for ParkedRun<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParkedRun")
            .field("at", &self.at)
            .field("depth", &self.depth)
            .field("entries", &paths(self.entries().iter()))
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
    parent: &[R],
    above: usize,
    parked: &mut Vec<ParkedRun<R>>,
    run: ParkedRun<R>,
) -> Result<(), ParkedRunError> {
    let (at, depth) = (run.at, run.depth);
    let holds = (depth > above)
        .then(|| branched_run(parent, at, depth))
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
    if parked
        .iter()
        .filter(beside)
        .any(|held| held.entries().first().and_then(branch) == Some(parks))
    {
        return Err(ParkedRunError::BranchParked { branch: parks });
    }
    parked.push(run);
    Ok(())
}
