//! When the executor last drew, and the one release of its backend's transient pools owed once
//! no slot has drawn for [`IDLE_RECLAIM_AFTER`].
//!
//! A window that stays shown but draws nothing keeps what its last frames pooled (spare layer
//! targets, vertex and uniform buffers, scratch) until a memory-pressure notice comes, which may
//! be never. The idle release gives back what a frame refills on its own, the release a context
//! makes when no slot is shown ([`RasterBackend::reclaim_transient`]), and keeps what a pressure
//! reclaim would make the next frame rebuild: recordings, glyphs, pipelines, image textures.
//!
//! [`RasterBackend::reclaim_transient`]: super::RasterBackend::reclaim_transient

use std::time::Duration;

use web_time::Instant;

/// How long no slot draws, on the executor's clock, before the executor asks its backend once to
/// give back its transient pools.
pub(crate) const IDLE_RECLAIM_AFTER: Duration = Duration::from_secs(10);

/// Since when no slot drew, until the idle release ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Idle {
    /// No slot drew since this time: the release is due [`IDLE_RECLAIM_AFTER`] later.
    Since(Instant),
    /// Nothing is owed until a slot draws: the release ran, or no slot drew yet.
    Released,
}

impl Idle {
    /// A slot drew at `now`: the release is owed from it.
    pub(super) const fn drew(&mut self, now: Instant) {
        *self = Self::Since(now);
    }

    /// When the release is due; `None` while nothing is owed, and for a draw so late that its
    /// deadline is past what an instant holds.
    pub(super) fn due_at(self) -> Option<Instant> {
        match self {
            Self::Since(drew) => drew.checked_add(IDLE_RECLAIM_AFTER),
            Self::Released => None,
        }
    }

    /// Whether the release is due at `now`. A due release is taken: the state is
    /// [`Released`](Self::Released) from here on, whatever the release then does, so one that
    /// panics is not asked again on every turn.
    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        let due = self.due_at().is_some_and(|due| now >= due);
        if due {
            *self = Self::Released;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::{IDLE_RECLAIM_AFTER, Idle};
    use std::time::Duration;
    use web_time::Instant;

    /// Each row: the state, the time asked, whether the release is taken, the state after.
    #[test]
    fn a_release_is_due_once_the_idle_time_has_passed_since_the_last_draw() {
        let drew = Instant::now();
        let due = drew + IDLE_RECLAIM_AFTER;
        let just_before = due
            .checked_sub(Duration::from_nanos(1))
            .expect("a deadline after the draw");
        let rows = [
            (Idle::Released, due, false, Idle::Released),
            (Idle::Since(drew), drew, false, Idle::Since(drew)),
            (Idle::Since(drew), just_before, false, Idle::Since(drew)),
            (Idle::Since(drew), due, true, Idle::Released),
            (
                Idle::Since(drew),
                due + IDLE_RECLAIM_AFTER,
                true,
                Idle::Released,
            ),
        ];
        for (before, now, taken, after) in rows {
            let mut idle = before;
            assert_eq!(idle.take_due(now), taken, "{before:?} at {now:?}");
            assert_eq!(idle, after, "{before:?} at {now:?}");
        }
    }

    #[test]
    fn a_draw_owes_the_release_from_its_time_and_a_taken_release_owes_nothing() {
        let mut idle = Idle::Released;
        assert_eq!(idle.due_at(), None, "nothing drew yet");
        let drew = Instant::now();
        idle.drew(drew);
        assert_eq!(idle.due_at(), Some(drew + IDLE_RECLAIM_AFTER));
        let later = drew + Duration::from_secs(3);
        idle.drew(later);
        assert_eq!(
            idle.due_at(),
            Some(later + IDLE_RECLAIM_AFTER),
            "a later draw moves the deadline"
        );
        assert!(idle.take_due(later + IDLE_RECLAIM_AFTER));
        assert_eq!(idle.due_at(), None, "a taken release owes no wake");
    }
}
