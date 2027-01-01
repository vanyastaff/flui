//! Whether a window's next frame is asked for, and since when.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use web_time::Instant;

/// One window's request of its next frame: any thread asks, the window's own takes it as the
/// frame starts. What a thread wrote before it asked is seen by the frame that takes it.
#[derive(Debug)]
pub(crate) struct FrameAsked {
    made: Instant,
    /// When the frame was first asked for, in nanoseconds since `made`.
    since: AtomicU64,
}

impl FrameAsked {
    const NOT: u64 = u64::MAX;

    /// Ask for the next frame. One asked for already keeps its first time.
    pub(crate) fn ask(&self) {
        let since = u64::try_from(self.made.elapsed().as_nanos()).unwrap_or(Self::NOT - 1);
        self.since.fetch_min(since, Ordering::Release);
    }

    /// When the next frame was asked for first; `None` where nobody asked.
    pub(crate) fn since(&self) -> Option<Instant> {
        self.time(self.since.load(Ordering::Acquire))
    }

    /// The frame starts: when it was asked for first.
    pub(crate) fn take(&self) -> Option<Instant> {
        self.time(self.since.swap(Self::NOT, Ordering::AcqRel))
    }

    fn time(&self, since: u64) -> Option<Instant> {
        (since != Self::NOT).then(|| self.made + Duration::from_nanos(since))
    }
}

impl Default for FrameAsked {
    fn default() -> Self {
        Self {
            made: Instant::now(),
            since: AtomicU64::new(Self::NOT),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::hold::hold_for;

    /// A frame asked for again keeps its first time until it starts.
    /// Red-check: keep the newest time, and a frame that a busy thread kept waiting seems
    /// to have been asked for just now.
    /// ```diff
    /// src/owner/frame_asked.rs
    /// -        self.since.fetch_min(since, Ordering::Release);
    /// +        self.since.store(since, Ordering::Release);
    /// ```
    #[test]
    fn a_frame_asked_for_again_keeps_its_first_time() {
        let asked = FrameAsked::default();
        assert_eq!(asked.take(), None);
        let before = Instant::now();
        asked.ask();
        let after = Instant::now();
        hold_for(Duration::from_millis(2));
        asked.ask();
        let since = asked.since().expect("asked");
        assert!((before..=after).contains(&since));
        assert_eq!(asked.take(), Some(since));
        assert_eq!(asked.since(), None);
    }
}
