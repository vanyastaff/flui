//! How often a presentation's frames follow one another (ADR-0236, ADR-0518).

use std::{cell::Cell, time::Duration};

use flui_platform::{FrameRequest, RefreshPeriod, WindowDisplay};

/// What a presentation paces by: the display its window is on, as the host last derived it from
/// the platform's snapshot, and the intervals that the host told with the window's last frame.
///
/// Shared with the haptics host, whose frame deadline reads it.
#[derive(Debug, Default)]
pub(crate) struct WindowPace {
    /// `None` is an unknown display.
    display: Cell<Option<WindowDisplay>>,
    /// `None` where the host shows a frame at each refresh, or paces none itself.
    told: Cell<Option<RefreshPeriod>>,
    /// `None` where the window's motion tracks are drawn as often as its frames.
    tracks: Cell<Option<RefreshPeriod>>,
}

impl WindowPace {
    pub(crate) fn display(&self) -> Option<WindowDisplay> {
        self.display.get()
    }

    /// The window is on `display` now: what the host told was of the display before.
    pub(crate) fn set_display(&self, display: Option<WindowDisplay>) {
        self.display.set(display);
        self.told.set(None);
        self.tracks.set(None);
    }

    /// The host tells the intervals of the window's frames and tracks with `request`. Whether
    /// it told another of the frames before.
    pub(crate) fn tells(&self, request: &FrameRequest) -> bool {
        self.tracks.set(request.track_interval);
        self.told.replace(request.interval) != request.interval
    }

    /// The time from one frame of the window to the next; `None` while the host told none and the
    /// display's refresh period is unknown.
    pub(crate) fn interval(&self) -> Option<Duration> {
        let period = || self.display.get()?.refresh_period;
        self.told.get().or_else(period).map(RefreshPeriod::get)
    }

    /// The time from one draw of the window's motion tracks to the next; `None` as
    /// [`Self::interval`].
    pub(crate) fn track_interval(&self) -> Option<Duration> {
        let tracks = self.tracks.get().map(RefreshPeriod::get);
        tracks.or_else(|| self.interval())
    }
}
