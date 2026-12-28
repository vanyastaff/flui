//! What a [`Router`](super::Router) opens with: a stack and what is parked in
//! its branched runs, from the application's values to the entries they become
//! (ADR-0443 §4).

use std::borrow::Borrow;
use std::ops::Range;
use std::rc::Rc;

use super::guard::NavigationCause;
use super::parked::{Parked, branched_run, opening_of_one_branch};
use super::placement::StartedRuns;
use super::restore::SavedLevel;
use super::routable::Routable;
use super::router::{RouterEntry, RouterShared};
use crate::support::retirement::RetiredValues;

/// A route a Router opens with, and where it stood in the restored sequence:
/// what a parked run names its place by. `None` for one that was not restored.
pub(super) struct OpeningRoute<R> {
    pub(super) route: R,
    pub(super) at: Option<usize>,
    /// The depth from which it is in runs of its own although it continues
    /// those of the entry below it.
    pub(super) starts: Option<usize>,
}

impl<R> OpeningRoute<R> {
    /// Whether it was restored from one of the places `holds`.
    fn stood_in(&self, holds: &Range<usize>) -> bool {
        self.at.is_some_and(|at| holds.contains(&at))
    }
}

impl<R> Borrow<R> for OpeningRoute<R> {
    fn borrow(&self) -> &R {
        &self.route
    }
}

/// `routes`, which nothing restored.
pub(super) fn unrestored<R>(routes: Vec<R>) -> Vec<OpeningRoute<R>> {
    let mut routes = RetiredValues(routes);
    let place = |route| OpeningRoute {
        route,
        at: None,
        starts: None,
    };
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
    /// Copies of what `level` holds.
    pub(super) fn restored(level: &SavedLevel<R>) -> Self {
        let (routes, starts) = (&level.routes.0, &level.starts);
        let by_place = starts.by_place(routes.len());
        let mut opening = Self::unrestored(Vec::new());
        for ((at, route), starts) in routes.iter().enumerate().zip(by_place) {
            opening.routes.0.push(OpeningRoute {
                route: route.clone(),
                at: Some(at),
                starts,
            });
        }
        for run in &level.parked.0 {
            // It was checked as it was attached.
            let Some(holds) = branched_run(routes, starts, run.at(), run.depth()) else {
                continue;
            };
            opening.parked.0.push(OpeningRun {
                holds,
                depth: run.depth(),
                opening: Self::restored(run.holds()),
            });
        }
        opening
    }
}

/// An entry the Router opened with, and where it stood in the restored
/// sequence.
pub(super) type OpenedEntry<R> = (Option<usize>, RouterEntry<R>);

impl<R: Routable> RouterShared<R> {
    /// Of `runs`, those whose branched run holds one of `opened`, the entries
    /// the guard admitted, each cut below the first of its own it does not:
    /// `Branches` builds the pages of what is parked with those shown. A run
    /// left with no entry is dropped, with those inside it. A redirect cuts as
    /// a refusal does: nobody is at a parked location.
    pub(super) fn admit_parked(
        &self,
        mut runs: RetiredValues<OpeningRun<R>>,
        opened: &[OpeningRoute<R>],
    ) -> RetiredValues<OpeningRun<R>> {
        let mut admitted = RetiredValues(Vec::new());
        let mut waiting = RetiredValues(std::mem::take(&mut runs.0));
        waiting.0.reverse();
        while let Some(run) = waiting.0.pop() {
            let OpeningRun {
                holds,
                depth,
                opening: Opening { mut routes, parked },
            } = run;
            if !opened.iter().any(|route| route.stood_in(&holds)) {
                continue;
            }
            // One branch of each branched run inside it is the one it shows.
            let mut routes = RetiredValues(opening_of_one_branch(std::mem::take(&mut routes.0)));
            let stopped = self.guard().and_then(|guard| {
                let asked = routes.0.iter().map(|opening| &opening.route);
                self.decide(&guard, None, asked, NavigationCause::Restore)
            });
            if let Some(stopped) = stopped {
                let refused = RetiredValues(routes.0.split_off(stopped.at));
                drop(stopped);
                drop(refused);
            }
            if routes.0.is_empty() {
                continue;
            }
            let parked = self.admit_parked(parked, &routes.0);
            admitted.0.push(OpeningRun {
                holds,
                depth,
                opening: Opening { routes, parked },
            });
        }
        admitted
    }

    /// Hold each of `runs`, [admitted](Self::admit_parked), those parked inside
    /// them included, in the branched run that `opened`, entries on the stack or
    /// parked, holds it in.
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
            let mut entries: Vec<OpenedEntry<R>> = Vec::with_capacity(routes.0.len());
            let mut started = StartedRuns::new();
            for OpeningRoute { route, at, starts } in std::mem::take(&mut routes.0) {
                let below = entries.last().map(|(_, below)| below);
                let runs = self.runs_for(&route, below, held, starts, &mut started);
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
            self.runs.borrow_mut().extend(started);
            self.parked.borrow_mut().push(Parked {
                branched,
                branch,
                entries: entries.iter().map(|(_, entry)| entry.clone()).collect(),
            });
            self.park_opening(parked, &entries);
        }
    }
}
