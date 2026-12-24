//! The display a presentation's window is on, and the time between its frames
//! that every reader paces by (ADR-0236, ADR-0518).
//!
//! The host derives a window's [`WindowDisplay`] from the platform's display
//! snapshot and delivers it as a window observation. The presentation stores
//! the last one it applied, and with it what the host tells in a frame request
//! where it shows each frame for several refreshes. Everything that depends on
//! how often the window's frames follow one another reads it from here, as one
//! value:
//!
//! - the desktop pacing fallback re-arms from [`UiRuntime::frame_interval`];
//! - the scheduler labels its frames with the shortest interval among the
//!   runtime's shown presentations before each frame begins, and the `frame`
//!   span carries it to the profiler, which judges a frame late against it;
//! - the pointer resampler's interpolation window is the presentation's interval
//!   when [`PointerResampling::FrameAligned`](crate::presentation::PointerResampling)
//!   is on;
//! - the presentation's haptics host multiplies the interval by its
//!   frame-deadline factor (ADR-0212 §4, `flui_interaction::haptic_frame_deadline`),
//!   reading the same value; an unknown one uses that function's
//!   60 Hz fallback.
//!
//! A display that reports no period is not a 60 Hz display, but the readers
//! need some cadence: they use [`DEFAULT_REFRESH_PERIOD`], a policy of this
//! crate, never a value the snapshot carries.

use std::time::Duration;

use flui_foundation::PresentationId;
use flui_interaction::pointer::SamplingClock;
use flui_platform::{FrameRequest, RefreshPeriod, SubpixelOrder, WindowDisplay};

use super::UiRuntime;
use super::preferences::pixel_context;
use crate::presentation::PresentationState;

/// The refresh period readers assume while the display's is unknown: one 60 Hz
/// frame. A guess that is too short costs wakes on the most common displays; one
/// that is too long costs at most one period of latency after idle.
pub const DEFAULT_REFRESH_PERIOD: Duration = Duration::from_micros(16_667);

/// The time from one frame of `presentation` to its next, as it paces by.
pub(super) fn interval_of(presentation: &PresentationState) -> Duration {
    (presentation.pace.interval()).unwrap_or(DEFAULT_REFRESH_PERIOD)
}

/// The time from one draw of `presentation`'s motion tracks to the next, which each of its scenes
/// states (ADR-0439 §3).
pub(super) fn track_interval_of(presentation: &PresentationState) -> Duration {
    (presentation.pace.track_interval()).unwrap_or(DEFAULT_REFRESH_PERIOD)
}

/// Whether tracks drawn every `stated` and due every `now` are drawn at another rate than the
/// window's, and not by another measure of the same one: a host may tell what it measured.
fn is_another_rate(stated: Duration, now: Duration) -> bool {
    stated.abs_diff(now) > stated / 16
}

impl UiRuntime {
    /// The display presentation `id`'s window is on, as the host last delivered
    /// it: `None` while the window names no display, one the platform's snapshot
    /// does not hold, or the presentation is not hosted here.
    #[must_use]
    pub fn window_display(&self, id: PresentationId) -> Option<WindowDisplay> {
        self.presentations.get(id)?.pace.display()
    }

    /// The stripes the text of presentation `id`'s window takes: what its display, the scale its
    /// content is laid out for and the user's preference say together
    /// ([`WindowDisplay::text_stripes`]). `None` for grayscale text.
    #[must_use]
    pub fn window_text_stripes(&self, id: PresentationId) -> Option<SubpixelOrder> {
        let presentation = self.presentations.get(id)?;
        let scale = pixel_context(presentation);
        let preferences = self.preferences.borrow();
        let smoothing = (preferences.as_ref()).and_then(|current| current.values.text_smoothing());
        presentation.pace.display()?.text_stripes(scale, smoothing)
    }

    /// The time from one frame of presentation `id` to its next: what its host
    /// told with the window's last frame ([`FrameRequest::interval`]), its
    /// display's refresh period where it told none, or
    /// [`DEFAULT_REFRESH_PERIOD`] while that is unknown. It follows the
    /// display, so a window moved to a display that reports nothing returns to
    /// the default rather than keeping the previous display's period.
    ///
    /// [`FrameRequest::interval`]: flui_platform::FrameRequest::interval
    #[must_use]
    pub fn frame_interval(&self, id: PresentationId) -> Duration {
        (self.presentations.get(id)).map_or(DEFAULT_REFRESH_PERIOD, interval_of)
    }

    /// The shortest frame interval among this runtime's shown presentations:
    /// the strictest cadence any window being produced for runs at. A window on
    /// a slower display beside a faster one is judged against the faster, so its
    /// jank statistics are pessimistic, never optimistic. A hidden or closing
    /// window is not produced for and does not count.
    fn shortest_frame_interval(&self) -> Duration {
        self.presentations
            .iter()
            .filter(|presentation| presentation.is_shown())
            .map(interval_of)
            .min()
            .unwrap_or(DEFAULT_REFRESH_PERIOD)
    }

    /// Label the scheduler's frames with the interval of the window being
    /// produced for. Runs before the frame begins, so the frame's span carries
    /// this frame's interval and not the last one's.
    pub(crate) fn publish_frame_interval(&self) {
        self.scheduler
            .set_frame_interval(self.shortest_frame_interval());
    }

    /// Apply the display the host derived for presentation `id`'s window.
    /// An unchanged value does nothing, so a host may deliver its derivation as
    /// often as it likes.
    ///
    /// A change moves everything that follows the display, then stores the value
    /// last: if any step fails part-way, the presentation still holds the
    /// previous value and the host's next delivery, even of an equal value,
    /// applies it again. The steps are idempotent.
    pub(crate) fn apply_window_display(&self, id: PresentationId, display: Option<WindowDisplay>) {
        let Some(presentation) = self.presentations.get(id) else {
            return;
        };
        if presentation.pace.display() == display {
            return;
        }
        let period = display.and_then(|display| display.refresh_period);
        let period = period.map_or(DEFAULT_REFRESH_PERIOD, RefreshPeriod::get);
        Self::sample_pointers_each(presentation, period);
        // A new display can answer different gesture geometry: re-read it
        // through the barrier a pixel-ratio change uses.
        self.reread_gesture_geometry_for(id);
        self.request_redraw_for(presentation);
        presentation.pace.moves_to(display);
        Self::restate_track_interval(presentation);
    }

    /// The host told the intervals of `presentation`'s frames and tracks with the `request` of
    /// the frame that follows.
    pub(super) fn note_frame_interval(presentation: &PresentationState, request: &FrameRequest) {
        if presentation.pace.tells(request) {
            Self::sample_pointers_each(presentation, interval_of(presentation));
        }
        Self::restate_track_interval(presentation);
    }

    /// Have `presentation`'s next frame submit its scene, though nothing in it may have changed,
    /// where a track of the one submitted last still moves and is drawn at another rate than it
    /// is due at now: a scene states the interval, and nothing else tells the raster side.
    fn restate_track_interval(presentation: &PresentationState) {
        let stated = presentation.tracks_move_each();
        if stated.is_some_and(|stated| is_another_rate(stated, track_interval_of(presentation))) {
            Self::mark_root_needs_paint(presentation);
        }
    }

    /// The pointer resampler's frame-aligned window is the time between two
    /// frames, so it follows them instead of the 60 Hz the binding starts with.
    fn sample_pointers_each(presentation: &PresentationState, period: Duration) {
        presentation
            .gestures()
            .set_sampling_clock(SamplingClock::Fixed { period });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_platform::{DisplayKey, DisplayRegistry, RefreshPeriod, WindowDisplay};

    use super::*;

    /// A runtime whose primary presentation is on a display of `micros`
    /// microseconds, delivered the way the host does.
    fn runtime_on(micros: u64) -> (UiRuntime, PresentationId) {
        let runtime = UiRuntime::for_test();
        let id = runtime.presentation_id();
        let display = WindowDisplay::new(
            DisplayRegistry::new()
                .mint(&DisplayKey::Injected(1))
                .expect("id"),
            Some(RefreshPeriod::try_from(Duration::from_micros(micros)).expect("period")),
        );
        runtime.apply_window_display(id, Some(display));
        (runtime, id)
    }

    #[test]
    fn the_frame_interval_follows_a_display_change() {
        let (runtime, id) = runtime_on(16_000);
        assert_eq!(runtime.frame_interval(id), Duration::from_millis(16));
        let faster = WindowDisplay::new(
            DisplayRegistry::new()
                .mint(&DisplayKey::Injected(2))
                .expect("id"),
            Some(RefreshPeriod::try_from(Duration::from_millis(8)).expect("period")),
        );
        runtime.apply_window_display(id, Some(faster));
        assert_eq!(
            runtime.frame_interval(id),
            Duration::from_millis(8),
            "the interval kept the previous display's period"
        );
        let unknown = WindowDisplay::new(
            DisplayRegistry::new()
                .mint(&DisplayKey::Injected(3))
                .expect("id"),
            None,
        );
        runtime.apply_window_display(id, Some(unknown));
        assert_eq!(
            runtime.frame_interval(id),
            DEFAULT_REFRESH_PERIOD,
            "a display that reports nothing returns to the default"
        );
    }

    /// A display change whose redraw wake fails leaves the previous value, so
    /// the host's next delivery of the same value applies it again.
    #[test]
    fn a_failed_wake_keeps_the_display_owed() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let fail = Arc::new(AtomicBool::new(false));
        let failing = Arc::clone(&fail);
        let runtime = crate::ui_runtime::tests::new_runtime(Arc::new(move || {
            assert!(!failing.load(Ordering::SeqCst), "injected wake failure");
        }))
        .expect("runtime");
        let id = runtime.presentation_id();
        let display = WindowDisplay::new(
            DisplayRegistry::new()
                .mint(&DisplayKey::Injected(1))
                .expect("id"),
            Some(RefreshPeriod::try_from(Duration::from_millis(8)).expect("period")),
        );

        fail.store(true, Ordering::SeqCst);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.apply_window_display(id, Some(display));
        }));
        assert!(unwound.is_err(), "the injected wake failure unwinds");
        assert_eq!(
            runtime.frame_interval(id),
            DEFAULT_REFRESH_PERIOD,
            "a failed apply stored its value"
        );

        fail.store(false, Ordering::SeqCst);
        runtime.apply_window_display(id, Some(display));
        assert_eq!(
            runtime.frame_interval(id),
            Duration::from_millis(8),
            "the equal value after a failed apply was not applied"
        );
    }
}
