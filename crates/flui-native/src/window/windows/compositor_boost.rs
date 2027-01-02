//! Dynamic Refresh Rate (DRR) boost state machine for Windows 11 (`DCompositionBoostCompositorClock`).
//!
//! The state machine itself is pure (`#[forbid(unsafe_code)]`) and runs on every host. It raises
//! the boost only when sustained frames arrive within [`ACTIVE_FRAME_WINDOW`] or an interactive
//! hold (such as live resize) is active, and drops the boost on idle or shutdown with zero timers
//! or background threads.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "off Windows the pure state machine is compiled for its tests"
    )
)]

use std::time::Duration;

use web_time::Instant;

/// Maximum gap between consecutive frames that counts as an active animation or interaction stream
/// warranting a Dynamic Refresh Rate boost.
pub(crate) const ACTIVE_FRAME_WINDOW: Duration = Duration::from_millis(120);

/// Pure boost state machine shared across all windows of one platform instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CompositorBoost {
    boosted: bool,
    holds: u32,
    last_frame: Option<Instant>,
}

impl CompositorBoost {
    /// Record a frame starting at `now`. Returns `Some(enable)` only when the boost state flips.
    pub(crate) fn note_frame(&mut self, now: Instant) -> Option<bool> {
        let sustained = self
            .last_frame
            .is_some_and(|previous| now.saturating_duration_since(previous) <= ACTIVE_FRAME_WINDOW);
        self.last_frame = Some(now);
        let want = self.holds > 0 || sustained;
        self.transition(want)
    }

    /// Hold the compositor clock boosted while a modal interaction (such as live resize) runs.
    pub(crate) fn begin_hold(&mut self) -> Option<bool> {
        self.holds = self.holds.saturating_add(1);
        self.transition(true)
    }

    /// Release one interaction hold at `now`, dropping boost if no active frame stream remains.
    pub(crate) fn end_hold(&mut self, now: Instant) -> Option<bool> {
        self.holds = self.holds.saturating_sub(1);
        let sustained = self
            .last_frame
            .is_some_and(|previous| now.saturating_duration_since(previous) < ACTIVE_FRAME_WINDOW);
        self.transition(self.holds > 0 || sustained)
    }

    /// Drop boost if no holds remain and the last frame is at least [`ACTIVE_FRAME_WINDOW`] old.
    pub(crate) fn on_idle(&mut self, now: Instant) -> Option<bool> {
        if !self.boosted || self.holds > 0 {
            return None;
        }
        let idle = self
            .last_frame
            .is_none_or(|previous| now.saturating_duration_since(previous) >= ACTIVE_FRAME_WINDOW);
        idle.then(|| {
            self.boosted = false;
            false
        })
    }

    /// Next instant at which an active unheld boost should be checked for idle
    /// settle; `None` when not boosted or while an interaction hold is active.
    pub(crate) fn idle_deadline(&self) -> Option<Instant> {
        if !self.boosted || self.holds > 0 {
            return None;
        }
        self.last_frame
            .map(|previous| previous + ACTIVE_FRAME_WINDOW)
    }

    /// Drop any active boost unconditionally (platform teardown).
    pub(crate) fn release(&mut self) -> Option<bool> {
        self.holds = 0;
        self.last_frame = None;
        self.transition(false)
    }

    #[cfg(test)]
    pub(crate) const fn is_boosted(&self) -> bool {
        self.boosted
    }

    fn transition(&mut self, want: bool) -> Option<bool> {
        if self.boosted == want {
            return None;
        }
        self.boosted = want;
        Some(want)
    }
}

/// Owner-thread controller bridging [`CompositorBoost`] to [`Win32CompositorClock`].
#[cfg(windows)]
pub(crate) struct CompositorBoostController {
    state: std::cell::Cell<CompositorBoost>,
    clock: crate::owner::windows::imports::Win32CompositorClock,
}

#[cfg(windows)]
impl std::fmt::Debug for CompositorBoostController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompositorBoostController")
            .field("state", &self.state.get())
            .field("clock", &self.clock)
            .finish()
    }
}

#[cfg(windows)]
impl CompositorBoostController {
    pub(crate) fn for_build(build: crate::version::gate::windows::WindowsBuild) -> Self {
        Self {
            state: std::cell::Cell::new(CompositorBoost::default()),
            clock: crate::owner::windows::imports::Win32CompositorClock::for_build(build),
        }
    }

    pub(crate) fn note_frame(&self, now: Instant) {
        self.apply(|state| state.note_frame(now));
    }

    pub(crate) fn begin_hold(&self) {
        self.apply(CompositorBoost::begin_hold);
    }

    pub(crate) fn end_hold(&self, now: Instant) {
        self.apply(|state| state.end_hold(now));
    }

    pub(crate) fn on_idle(&self, now: Instant) {
        self.apply(|state| state.on_idle(now));
    }

    pub(crate) fn idle_deadline(&self) -> Option<Instant> {
        self.state.get().idle_deadline()
    }

    fn apply(&self, step: impl FnOnce(&mut CompositorBoost) -> Option<bool>) {
        let mut state = self.state.get();
        let change = step(&mut state);
        self.state.set(state);
        if let Some(enable) = change {
            let _ = self.clock.set_boost(enable);
        }
    }
}

#[cfg(windows)]
impl Drop for CompositorBoostController {
    fn drop(&mut self) {
        let mut state = self.state.get();
        if let Some(false) = state.release() {
            let _ = self.clock.set_boost(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use web_time::Instant;

    use super::{ACTIVE_FRAME_WINDOW, CompositorBoost};

    #[test]
    fn isolated_frames_never_boost_while_sustained_frames_boost_once_and_settle_on_idle() {
        let t0 = Instant::now();
        let mut boost = CompositorBoost::default();

        // A single isolated redraw (cursor blink) does not engage boost.
        assert_eq!(boost.note_frame(t0), None);
        assert!(!boost.is_boosted());

        // Another isolated frame well after the active window stays unboosted.
        let t1 = t0 + ACTIVE_FRAME_WINDOW + Duration::from_millis(50);
        assert_eq!(boost.note_frame(t1), None);
        assert!(!boost.is_boosted());

        // Sustained 120 Hz frames engage boost exactly once and emit no redundant transitions.
        let t2 = t1 + Duration::from_millis(8);
        assert_eq!(boost.note_frame(t2), Some(true));
        assert!(boost.is_boosted());
        assert_eq!(boost.idle_deadline(), Some(t2 + ACTIVE_FRAME_WINDOW));
        let t3 = t2 + Duration::from_millis(8);
        assert_eq!(boost.note_frame(t3), None);
        assert_eq!(boost.idle_deadline(), Some(t3 + ACTIVE_FRAME_WINDOW));
        assert_eq!(boost.on_idle(t3 + Duration::from_millis(30)), None);

        // Once the active window elapses without new frames, boost drops once.
        let idle = t3 + ACTIVE_FRAME_WINDOW;
        assert_eq!(boost.on_idle(idle), Some(false));
        assert!(!boost.is_boosted());
        assert_eq!(boost.idle_deadline(), None);
        assert_eq!(boost.on_idle(idle + Duration::from_secs(1)), None);
    }

    #[test]
    fn interaction_holds_refcount_cleanly_and_release_clears_active_boost() {
        let t0 = Instant::now();
        let mut boost = CompositorBoost::default();

        assert_eq!(boost.begin_hold(), Some(true));
        assert_eq!(boost.begin_hold(), None);
        assert_eq!(boost.on_idle(t0 + Duration::from_secs(5)), None);
        assert_eq!(boost.end_hold(t0 + Duration::from_secs(5)), None);
        assert!(boost.is_boosted());
        assert_eq!(boost.end_hold(t0 + Duration::from_secs(5)), Some(false));
        assert!(!boost.is_boosted());
        // Extra end_hold saturates at zero without underflowing.
        assert_eq!(boost.end_hold(t0 + Duration::from_secs(5)), None);

        assert_eq!(boost.begin_hold(), Some(true));
        assert_eq!(boost.release(), Some(false));
        assert_eq!(boost.release(), None);
    }
}
