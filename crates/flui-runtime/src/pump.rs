//! What one [`UiRuntime::pump`](crate::ui_runtime::UiRuntime::pump) reads and
//! reports: the frame clock it samples once, and the outcome it hands back to
//! the host's pacing.
//!
//! The host decides *whether* a wake becomes a frame (its per-backend wake
//! gate, ADR-0353); the pump is the frame itself once that gate says render.

/// Where a pump reads its frame's timestamp (the vsync time).
///
/// Read once per pump and handed to the scheduler's begin frame (its frame
/// timing, and the timestamp every transient and post-frame callback
/// receives) and to the UI runtime's `AnimationRegistry` tick, so `AnimationRegistry` controllers
/// advance on the frame's clock rather than on whenever the tick read the wall clock.
///
/// Each presentation projects this timestamp through its `MotionClock` before
/// sampling its controllers with a typed `FrameTick`.
pub trait FrameClockSource {
    /// This frame's timestamp. Called exactly once per pump.
    fn frame_time(&mut self) -> web_time::Instant;
}

/// A clock the host has already read: the one `now` a wake samples for its
/// pacing feedback is also that frame's timestamp.
#[derive(Debug, Clone, Copy)]
pub struct SampledClock(pub web_time::Instant);

impl FrameClockSource for SampledClock {
    fn frame_time(&mut self) -> web_time::Instant {
        self.0
    }
}

/// The workspace's one virtual clock, [`flui_foundation::ManualClock`], is
/// also a pump's frame clock: a test advances it by hand, so a pump's frame
/// timestamp — and every `AnimationRegistry` controller ticked at it — is a value the
/// test controls rather than whatever the wall clock read. It is the clock
/// `flui-testing`'s headless binding already drives its gesture-arena
/// deadlines from, so a driver that pumps a UI runtime off the same handle keeps
/// the frame timestamp and those deadlines on one timeline (clones share it).
///
/// A UI runtime built on [`flui_scheduler::ClockSource::Manual`] with a clone of
/// the same clock measures frame time from that clock's reading at
/// construction, so its frame timestamps, gesture deadlines and produce gate
/// all sit on the one timeline the test advances.
impl FrameClockSource for flui_foundation::ManualClock {
    fn frame_time(&mut self) -> web_time::Instant {
        flui_foundation::MonotonicClock::now(self)
    }
}

/// What one pump did.
///
/// Fields stay private behind accessors so later facts can be added without
/// breaking a host that reads this one. The default is a turn that ran no
/// frame: nothing reached `present()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[must_use]
pub struct PumpOutcome {
    presented: bool,
}

impl PumpOutcome {
    pub(crate) const fn new(presented: bool) -> Self {
        Self { presented }
    }

    /// Whether the frame reached `present()`. The host's no-present fallback
    /// pacing keys off this: the display paces a presented frame, and one that
    /// was not presented carries no pacing signal.
    #[must_use]
    pub const fn presented(self) -> bool {
        self.presented
    }
}
