//! The state of a level read whole: its routes, where among them a run starts
//! and what is parked in its runs, as `RouterHandle::save` answers it
//! (ADR-0443 §4).

use std::cell::OnceCell;
use std::rc::Rc;

use super::level::RouteValue;
use super::parked::{ParkedEntries, in_one_run};
use super::restore::{ParkedRun, RunStart, RunStarts, SavedLevel};
use super::routable::Routable;
use super::router::{RouterEntry, RouterRetiredValues, RouterShared};
use super::run::RunKey;
use crate::retirement::RetiredValues;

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
    /// `routes`, with nothing parked: those of a run that has left the stack.
    pub(super) const fn left(routes: Vec<RouteValue>) -> Self {
        Self {
            routes: RetiredValues(routes),
            changes: Vec::new(),
            parked: Vec::new(),
        }
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.routes.0.is_empty()
    }

    /// `entries`, with what of `parked_entries` is parked in their runs below the first
    /// `above`, each with what is parked inside it. Runs no user code.
    fn of<R: Routable>(
        parked_entries: &[ParkedEntries<R>],
        entries: &[RouterEntry<R>],
        above: usize,
    ) -> Self {
        let place = |run: &ParkedEntries<R>| {
            let in_run =
                |entry: &RouterEntry<R>| entry.runs.iter().position(|held| *held == run.branched);
            let places = entries.iter().map(in_run).enumerate();
            let (at, level) = { places }.find_map(|(at, level)| Some((at, level?)))?;
            let depth = level + 1;
            (depth > above).then(|| ParkedRoutes {
                at,
                depth,
                holds: Self::of(parked_entries, &run.entries, depth),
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
            parked: parked_entries.iter().filter_map(place).collect(),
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
            placed: OnceCell::new(),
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
        let level = LevelRoutes::of(&self.parked_entries.borrow(), &entries.0, above);
        (level, above)
    }
}
