//! A wait for what comes from outside the test's own code, and says nothing when it is there: a file
//! another process writes, a window system, a decode on a thread a library owns.
//!
//! ```
//! use std::time::Duration;
//! use flui_foundation::testing::eventually;
//!
//! let (tell, told) = std::sync::mpsc::channel();
//! std::thread::spawn(move || tell.send(7));
//! let seven = eventually("the thread tells its number", Duration::from_secs(5), || {
//!     told.try_recv().ok()
//! });
//! assert_eq!(seven, 7);
//! ```
//!
//! It is the last choice, as each ask costs a pause:
//!
//! - a thread of the test's own tells through a channel or a
//!   [`CrossThreadCondvar`](crate::sync::CrossThreadCondvar), which wakes at once;
//! - a child process is [`child`](super::child)'s to wait for;
//! - what changes on a virtual clock waits on that clock.
//!
//! It cannot show that something did **not** happen: wait for a later event by which it would have.

use std::fmt;
use std::time::{Duration, Instant};

/// The pause after the first ask. Each later one is twice as long, up to [`LONGEST`].
const FIRST: Duration = Duration::from_micros(250);

/// The longest pause: what the end of a wait may be late by.
const LONGEST: Duration = Duration::from_millis(16);

/// Asks `condition` until it has a value, and returns that value.
///
/// The condition runs on this thread and **many times**, how many depends on the machine: what it
/// does besides looking has to be right to do again. It is asked at least once, and once more after
/// `limit` has passed, so a thread that was off the processor for the whole limit still gets the
/// answer. A condition without a value says `then_some(())`.
///
/// `limit` is for something that will never come, not for a slow machine: a wait that ends well
/// does not get longer by it.
///
/// # Panics
///
/// When there is no value within `limit`: with `what`, the time it took and the count of asks, at the
/// caller's line. A panic of `condition` passes through.
#[track_caller]
pub fn eventually<T>(what: &str, limit: Duration, condition: impl FnMut() -> Option<T>) -> T {
    match try_eventually(limit, condition) {
        Ok(value) => value,
        Err(never) => panic!("{what}: {never}"),
    }
}

/// [`eventually`] for a test that has more to say about a failure than what it waited for.
///
/// # Errors
///
/// [`NotInTime`] when there is no value within `limit`.
pub fn try_eventually<T>(
    limit: Duration,
    mut condition: impl FnMut() -> Option<T>,
) -> Result<T, NotInTime> {
    let start = Instant::now();
    let mut pause = FIRST;
    let mut asks = 0;
    loop {
        // Read before the ask: the last ask begins after the limit.
        let waited = start.elapsed();
        asks += 1;
        if let Some(value) = condition() {
            return Ok(value);
        }
        if waited >= limit {
            return Err(NotInTime { waited, asks });
        }
        // Nothing tells this thread of the event, which is why the caller is here.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: nothing tells of what the caller waits for, which is why it asks here"
        )]
        std::thread::sleep(pause.min(limit.saturating_sub(start.elapsed())));
        pause = (pause * 2).min(LONGEST);
    }
}

/// What [`try_eventually`] waited for did not come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotInTime {
    waited: Duration,
    asks: usize,
}

impl fmt::Display for NotInTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { waited, asks } = self;
        write!(f, "not in {waited:.1?}, asked {asks} times")
    }
}

impl std::error::Error for NotInTime {}
