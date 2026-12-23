//! How long a run waits, in the slices its guard is asked between: the pause of a sequence, and the
//! echo of a lane's own first event.

use std::time::Duration;

/// How long a pause waits between two looks at the guard and at whether the process is asked to
/// end, either of which ends the run there.
pub const WATCH_SLICE: Duration = Duration::from_millis(50);

/// How long a lane waits for its guard to see an event it sent. A guard that stopped seeing the
/// lane's own input (a Windows hook the OS removed for answering too slowly, an X server that
/// stopped delivering) can no longer tell the person's input from the lane's.
pub const ECHO_WITHIN: Duration = Duration::from_millis(500);

/// `pause` as the slices it is waited out in, each at most [`WATCH_SLICE`], adding up to it.
pub fn slices(pause: Duration) -> impl Iterator<Item = Duration> {
    let mut left = pause;
    std::iter::from_fn(move || {
        if left.is_zero() {
            return None;
        }
        let slice = left.min(WATCH_SLICE);
        left -= slice;
        Some(slice)
    })
}
