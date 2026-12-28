//! Many orders of the same threads: a scenario of several threads is run again
//! and again, and each run lets them meet in another order.
//!
//! A race shows in a test that starts threads and sleeps only when the
//! scheduler happens to stop one of them in the few instructions that matter.
//! [`Schedules`] takes the choice away from it. The threads of a run take
//! turns: one executes at a time, and before each operation of
//! [`flui_foundation::sync`](crate::sync) a seeded choice says which goes on.
//! A failure names its seed, and [`Schedules::only`] runs that order again.
//!
//! ```
//! use std::sync::Arc;
//! use flui_foundation::sync::{CrossThreadMutex, thread};
//! use flui_foundation::testing::schedules::Schedules;
//!
//! Schedules::new(100).run(|| {
//!     let sum = Arc::new(CrossThreadMutex::new(0));
//!     let other = Arc::clone(&sum);
//!     let adder = thread::start("adder", move || *other.lock() += 1).unwrap();
//!     *sum.lock() += 1;
//!     adder.join().unwrap();
//!     assert_eq!(*sum.lock(), 2);
//! });
//! ```
//!
//! # What a run sees
//!
//! - The locks, condition variables, atomics and threads of
//!   [`flui_foundation::sync`](crate::sync), and what is named by
//!   [`crossing`](crate::sync::crossing). A thread that blocks on anything
//!   else (a channel's `recv`, a sleep) stops the run, which then fails.
//! - No time: a wait with a timeout ends by its notification, or at once where
//!   its time is over when it is called. So a wake-up that was lost, and that a
//!   timeout makes up for in the application, fails here as "no thread can go
//!   on".
//! - Sequentially consistent memory: an atomic with too weak an `Ordering` is
//!   not found here.
//!
//! A panic of a started thread fails the run unless the thread is joined; then
//! it is the answer of [`join`](crate::sync::thread::StartedThread::join).
//!
//! It samples the orders and proves nothing about those it did not run.

use std::sync::Arc;
use std::time::Duration;

use crate::sync::turns::Run;

/// How long a run may stand still in real time before it counts as blocked.
const PATIENCE: Duration = Duration::from_secs(60);

/// Which orders of a scenario to run.
#[derive(Clone, Debug)]
pub struct Schedules {
    first: u64,
    runs: u64,
    steps: u64,
}

/// What a passed exploration covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Explored {
    /// How many times the scenario ran.
    pub runs: u64,
    /// How many different orders those runs were: near one, and the scenario
    /// has no place where its threads meet.
    pub orders: usize,
}

/// The order in which a scenario failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedOrder {
    /// The seed that gives the order again ([`Schedules::only`]).
    pub seed: u64,
    /// The scenario's panic, a panic of a thread nobody joined, or which threads
    /// could not go on. Where a panic's unwinding is what cannot go on, it says
    /// so, and the panic itself is in the test's output.
    pub what: String,
}

impl Schedules {
    /// The orders of the seeds from 0 to `runs`.
    #[must_use]
    pub const fn new(runs: u64) -> Self {
        Self {
            first: 0,
            runs,
            steps: 100_000,
        }
    }

    /// The one order `seed` gives: the one a failure named.
    #[must_use]
    pub const fn only(seed: u64) -> Self {
        Self {
            first: seed,
            ..Self::new(1)
        }
    }

    /// Take a run for endless after `steps` operations instead of 100 000.
    #[must_use]
    pub const fn at_most_steps(self, steps: u64) -> Self {
        Self { steps, ..self }
    }

    /// Run `scenario` in each order.
    ///
    /// # Panics
    /// When it fails in one, with the order's seed: it or a thread nobody joined
    /// panicked, no thread could go on, or the threads did not end.
    #[track_caller]
    pub fn run(self, scenario: impl Fn() + Send + Sync + 'static) -> Explored {
        match self.explore(scenario) {
            Ok(explored) => explored,
            Err(FailedOrder { seed, what }) => {
                panic!("the threads met in an order that fails (`Schedules::only({seed})`): {what}")
            }
        }
    }

    /// Run `scenario` in each order until it fails in one.
    ///
    /// # Errors
    /// The first order it failed in.
    pub fn explore(
        self,
        scenario: impl Fn() + Send + Sync + 'static,
    ) -> Result<Explored, FailedOrder> {
        let scenario = Arc::new(scenario);
        let mut orders = rustc_hash::FxHashSet::default();
        for run in 0..self.runs {
            let seed = self.first.wrapping_add(run);
            let once = Arc::clone(&scenario);
            let order = Run::explore(seed, self.steps, PATIENCE, move || once())
                .map_err(|what| FailedOrder { seed, what })?;
            orders.insert(order);
        }
        Ok(Explored {
            runs: self.runs,
            orders: orders.len(),
        })
    }
}
