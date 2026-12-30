//! What a random or explored test has to run into for its pass to mean
//! something.
//!
//! A property over random cases holds of a case that never gets near the state
//! in question, and so does a test all of whose cases are such. A [`Goal`] names
//! the state, the test marks it where a case is in it, and the test fails at
//! its end if too few were.
//!
//! ```
//! use flui_foundation::testing::goals::Goals;
//!
//! let goals = Goals::new();
//! let wraps = goals.must("an addition wrapped");
//! for case in 0..64_u32 {
//!     let (left, right) = (case * 4, case * 3);
//!     let sum = (left as u8).wrapping_add(right as u8);
//!     wraps.reach_if(sum < left as u8);
//!     assert_eq!(u32::from(sum), (left + right) % 256);
//! }
//! ```
//!
//! A goal is marked by what the case shows, never by what the test meant to
//! set up: a count of the cases made for it says nothing about the code.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::panic::Location;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The goals of one test, all of which have to be reached by the time this
/// drops.
///
/// # Panics
/// Dropping it panics when a goal was missed, naming each. A case that fails has to
/// panic before that, not return its failure past the goals. Not while another
/// panic unwinds: that one says more.
#[derive(Debug)]
#[must_use = "the goals are checked when this drops, so it has to outlive the cases"]
pub struct Goals {
    made_at: &'static Location<'static>,
    goals: RefCell<Vec<Goal>>,
}

/// A state the cases of a test have to run into. Its clones, on whatever
/// thread, count together.
#[derive(Clone, Debug)]
pub struct Goal(Arc<Reached>);

#[derive(Debug)]
struct Reached {
    what: Cow<'static, str>,
    wanted: u64,
    times: AtomicU64,
}

impl Goals {
    /// No goals yet.
    #[track_caller]
    #[expect(
        clippy::new_without_default,
        reason = "a default made by generic code would not know the test's place"
    )]
    pub const fn new() -> Self {
        Self {
            made_at: Location::caller(),
            goals: RefCell::new(Vec::new()),
        }
    }

    /// A goal at least one case has to reach. `what` says what happened, as in
    /// "a frame was taken over".
    #[must_use = "a goal nobody marks is missed"]
    pub fn must(&self, what: impl Into<Cow<'static, str>>) -> Goal {
        self.must_times(1, what)
    }

    /// A goal to reach `wanted` times, for a state that a single case does not
    /// say enough about.
    #[must_use = "a goal nobody marks is missed"]
    pub fn must_times(&self, wanted: u64, what: impl Into<Cow<'static, str>>) -> Goal {
        let goal = Goal(Arc::new(Reached {
            what: what.into(),
            wanted,
            times: AtomicU64::new(0),
        }));
        self.goals.borrow_mut().push(goal.clone());
        goal
    }
}

impl Goal {
    /// This case is in the state.
    pub fn reach(&self) {
        self.0.times.fetch_add(1, Ordering::Relaxed);
    }

    /// This case is in the state if `is_there`.
    pub fn reach_if(&self, is_there: bool) {
        if is_there {
            self.reach();
        }
    }
}

impl Drop for Goals {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let mut missed = String::new();
        for Goal(goal) in self.goals.get_mut() {
            let times = goal.times.load(Ordering::Relaxed);
            if times < goal.wanted {
                let (what, wanted) = (&goal.what, goal.wanted);
                let _written = write!(missed, "\n- {what}: {times} of {wanted}");
            }
        }
        assert!(
            missed.is_empty(),
            "the cases of the test at {} passed without what they are for:{missed}",
            self.made_at
        );
    }
}

/// How many random cases a property draws: `usual`, or that many times the
/// `FLUI_CASES_TIMES` of the environment, for a deeper run.
///
/// The nightly run of `fuzz.yml` sets it. It is a factor and not a count, as
/// `PROPTEST_CASES` is, because a case of one property costs a hundred cases
/// of another, and each names its own `usual`.
///
/// # Panics
///
/// If the variable holds anything but a whole number from 1: a deep run that
/// was asked for and drew the usual cases would pass and say nothing.
#[must_use]
pub fn cases(usual: u32) -> u32 {
    let Some(times) = std::env::var_os("FLUI_CASES_TIMES") else {
        return usual;
    };
    let times = times.to_str().and_then(|times| times.parse().ok());
    let times: NonZeroU32 =
        times.expect("FLUI_CASES_TIMES must be a whole number from 1, the factor of the cases");
    usual.saturating_mul(times.get())
}
