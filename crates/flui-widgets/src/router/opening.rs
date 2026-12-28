//! What a [`Router`](super::Router) opens with: a stack and what is parked in
//! its branched runs, from the application's values to the entries they become
//! (ADR-0443 §4).

use std::borrow::Borrow;
use std::ops::Range;
use std::rc::Rc;

use super::parked::{Parked, branched_run, of_one_branch};
use super::placement::StartedRuns;
use super::restore::ParkedRun;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use crate::support::retirement::RetiredValues;

/// A route a Router opens with, and where it stood in the restored sequence:
/// what a parked run names its place by. `None` for one that was not restored.
pub(super) struct OpeningRoute<R> {
    pub(super) route: R,
    pub(super) at: Option<usize>,
}

impl<R> Borrow<R> for OpeningRoute<R> {
    fn borrow(&self) -> &R {
        &self.route
    }
}

/// `routes`, which nothing restored.
pub(super) fn unrestored<R>(routes: Vec<R>) -> Vec<OpeningRoute<R>> {
    let mut routes = RetiredValues(routes);
    let place = |route| OpeningRoute { route, at: None };
    std::mem::take(&mut routes.0)
        .into_iter()
        .map(place)
        .collect()
}

/// A sequence of routes, bottom to top, with the runs parked in it.
pub(super) struct Opening<R> {
    pub(super) routes: RetiredValues<OpeningRoute<R>>,
    pub(super) parked: RetiredValues<OpeningRun<R>>,
}

/// What is parked in one branched run of an [`Opening`].
pub(super) struct OpeningRun<R> {
    /// Where the branched run stands in the sequence as it was restored.
    holds: Range<usize>,
    depth: usize,
    opening: Opening<R>,
}

impl<R> Opening<R> {
    /// `routes`, with nothing parked.
    pub(super) fn unrestored(routes: Vec<R>) -> Self {
        Self {
            routes: RetiredValues(unrestored(routes)),
            parked: RetiredValues(Vec::new()),
        }
    }
}

impl<R: Routable> Opening<R> {
    /// Copies of `routes` and of the runs `parked` in them.
    pub(super) fn restored(routes: &[R], parked: &[ParkedRun<R>]) -> Self {
        let mut opening = Self::unrestored(Vec::new());
        for (at, route) in routes.iter().enumerate() {
            opening.routes.0.push(OpeningRoute {
                route: route.clone(),
                at: Some(at),
            });
        }
        for run in parked {
            // It was checked as it was attached.
            let Some(holds) = branched_run(routes, run.at(), run.depth()) else {
                continue;
            };
            opening.parked.0.push(OpeningRun {
                holds,
                depth: run.depth(),
                opening: Self::restored(run.entries(), run.parked()),
            });
        }
        opening
    }
}

/// An entry the Router opened with, and where it stood in the restored
/// sequence.
pub(super) type OpenedEntry<R> = (Option<usize>, RouterEntry<R>);

impl<R: Routable> RouterShared<R> {
    /// Hold each of `runs`, those parked inside them included, in the branched
    /// run that `opened`, entries on the stack or parked, holds it in. One whose
    /// branched run the guard left nothing of is dropped.
    pub(super) fn park_opening(
        &self,
        mut runs: RetiredValues<OpeningRun<R>>,
        opened: &[OpenedEntry<R>],
    ) {
        for run in std::mem::take(&mut runs.0) {
            let holds = |at: &Option<usize>| at.is_some_and(|at| run.holds.contains(&at));
            let near = opened.iter().find(|(at, _)| holds(at));
            let Some((held, branched)) = near.and_then(|(_, near)| {
                let held = near.runs.get(..run.depth)?;
                Some((held, *held.last()?))
            }) else {
                continue;
            };
            let Opening { mut routes, parked } = run.opening;
            // One branch of each branched run inside it is the one it shows.
            let mut routes = RetiredValues(of_one_branch::<R, _>(std::mem::take(&mut routes.0)));
            let mut entries: Vec<OpenedEntry<R>> = Vec::with_capacity(routes.0.len());
            for OpeningRoute { route, at } in std::mem::take(&mut routes.0) {
                let below = entries.last().map(|(_, below)| below);
                let mut started = StartedRuns::new();
                let runs = self.runs_for(&route, below, held, &mut started);
                self.runs.borrow_mut().extend(started);
                let entry = RouterEntry {
                    key: self.keys.entry(),
                    route: Rc::new(route),
                    runs,
                    revision: 0,
                };
                entries.push((at, entry));
            }
            let Some(branch) = entries.last().and_then(|(_, top)| top.branch_in(branched)) else {
                continue;
            };
            self.parked.borrow_mut().push(Parked {
                branched,
                branch,
                entries: entries.iter().map(|(_, entry)| entry.clone()).collect(),
            });
            self.park_opening(parked, &entries);
        }
    }
}
