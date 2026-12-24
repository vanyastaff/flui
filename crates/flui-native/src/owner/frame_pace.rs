//! How often a window's frames follow one another on its display (ADR-0518).

use std::{num::NonZeroU32, time::Duration};

/// How often a window's frames follow one another: at each refresh of its display, or at every
/// second or later one on a machine that saves energy.
///
/// The window's host starts its frames by it, and tells the UI runtime the interval with each
/// ([`FrameRequest::interval`](flui_platform::FrameRequest::interval)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FramePace {
    refresh: Duration,
    shown_for: NonZeroU32,
}

impl FramePace {
    /// The longest that a frame is shown for to save energy: a little over the period of a
    /// display of 60 Hz, whose modes say 59.94 too.
    const LONGEST: Duration = Duration::from_millis(17);

    /// The pace of a window on a display that refreshes every `refresh`, on a machine that `saves`
    /// energy or does not: a frame at each refresh, or for as many refreshes as [`Self::LONGEST`]
    /// holds, which is two of 120 or 144 Hz, and one of 60 or 100 Hz.
    pub(crate) fn of(refresh: Duration, saves: bool) -> Self {
        let refreshes = Self::LONGEST.as_nanos() / refresh.as_nanos().max(1);
        let shown_for = u32::try_from(refreshes).ok().and_then(NonZeroU32::new);
        Self {
            refresh,
            shown_for: shown_for.filter(|_| saves).unwrap_or(NonZeroU32::MIN),
        }
    }

    /// The pace on the same display of frames that nothing holds back to it: one at each refresh.
    #[cfg(any(windows, x11_host, test))]
    pub(crate) const fn at_each_refresh(self) -> Self {
        Self {
            shown_for: NonZeroU32::MIN,
            ..self
        }
    }

    /// The refresh period of the display.
    pub(crate) const fn refresh(self) -> Duration {
        self.refresh
    }

    /// For how many refreshes each frame is shown.
    pub(crate) const fn shown_for(self) -> NonZeroU32 {
        self.shown_for
    }

    /// The time from one frame to the next.
    pub(crate) const fn interval(self) -> Duration {
        self.refresh.saturating_mul(self.shown_for.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some 60 frames a second or more on any display, and each refresh where nothing saves
    /// energy.
    #[test]
    fn a_saving_machine_shows_60_frames_a_second_or_more() {
        for (hertz, saving) in [
            (30, 1),
            (60, 1),
            (75, 1),
            (100, 1),
            (117, 1),
            (119, 2),
            (120, 2),
            (144, 2),
            (165, 2),
            (180, 3),
            (240, 4),
            (360, 6),
            (500, 8),
        ] {
            let refresh = Duration::from_secs(1) / hertz;
            let shown = |saves| FramePace::of(refresh, saves).shown_for().get();
            assert_eq!((shown(false), shown(true)), (1, saving), "{hertz} Hz");
            let interval = FramePace::of(refresh, true).interval();
            assert!(interval <= FramePace::LONGEST.max(refresh), "{hertz} Hz");
        }
        // A display that says it is one of 59.94 Hz, and one whose period is unknown to its host.
        let ntsc = Duration::from_nanos(16_683_333);
        assert_eq!(FramePace::of(ntsc, true).interval(), ntsc);
        assert_eq!(FramePace::of(ntsc / 2, true).shown_for().get(), 2);
        assert_eq!(
            FramePace::of(Duration::ZERO, true).interval(),
            Duration::ZERO
        );
    }
}
