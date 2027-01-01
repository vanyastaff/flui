//! Frame pacing a presentation reads: the animation registry, motion policy and clock, shown
//! state and the frame-rate hold.

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{AnimationRegistry, FrameTick, NextTick};
use flui_scheduler::FrameClock;
use web_time::{Duration, Instant};

use super::PresentationState;
use crate::ui_runtime::DEFAULT_REFRESH_PERIOD;

impl PresentationState {
    /// A handle on this presentation's controller registry, for its tree's
    /// `AnimationRegistryScope`. Every clone observes the same registry; only
    /// [`Self::animation_registry_driver`] ticks or closes it (ADR-0382).
    #[must_use]
    pub(crate) fn animation_registry(&self) -> AnimationRegistry {
        self.animation_registry_driver.animation_registry().clone()
    }

    /// The driver of this presentation's controller registry: the frame path
    /// ticks it, and retirement closes it.
    #[must_use]
    pub(crate) fn animation_registry_driver(&self) -> &AnimationRegistryDriver {
        &self.animation_registry_driver
    }

    /// Hand the pipeline's ratio store to this presentation's [`AnimationRegistryDriver`]
    /// (ADR-0415 §3), so the registry a spring on a length rests against reads
    /// the one value paint and the scroll physics read. Assembly calls it once
    /// both exist; from then on every write of the pipeline owner's ratio
    /// reaches the registry.
    pub(super) fn share_device_pixel_ratio(&self) {
        self.animation_registry_driver
            .share_device_pixel_ratio(self.pipeline.shared_device_pixel_ratio());
    }

    /// Store this presentation's device pixel ratio (ADR-0415 §3) in its
    /// pipeline owner, which republishes semantics at it. The store is the one
    /// its pipeline cell and its [`AnimationRegistryDriver`] share, so both read it.
    pub(crate) fn set_device_pixel_ratio(
        &self,
        ratio: flui_foundation::geometry::DevicePixelRatio,
    ) {
        self.renderer()
            .root_pipeline_owner()
            .with_mut(|owner| owner.set_device_pixel_ratio(ratio));
    }

    /// This frame's animation tick for the UI runtime's raw frame time `raw`
    /// (measured from the UI runtime's start): monotonic and finite, so a stale
    /// or repeated `raw` repeats the time of the previous tick, no interval after it.
    ///
    /// The clock's borrow ends inside this call, before the caller hands the
    /// tick to [`AnimationRegistryDriver::tick_all`], which runs controller and listener code.
    ///
    /// The borrow ends before registry delivery invokes user code.
    pub(crate) fn motion_tick(&self, raw: Duration) -> FrameTick {
        let mut clock = self.motion_clock.borrow_mut();
        clock.set_frame_interval(self.pace.interval().unwrap_or(DEFAULT_REFRESH_PERIOD));
        clock.frame(raw)
    }

    pub(crate) fn motion_is_paused(&self) -> bool {
        self.motion_clock.borrow().is_paused()
    }

    /// Whether a running animation currently asks this presentation for
    /// frames: some controller runs, the motion clock is not paused, frames
    /// are enabled and the presentation is not hidden.
    pub(crate) fn animation_running(&self, frames_enabled: bool) -> bool {
        frames_enabled
            && !self.clock.is_hidden()
            && self
                .animation_registry_driver
                .animation_registry()
                .has_running()
            && !self.motion_is_paused()
    }

    /// Takes down, after a frame, until when the window shows each running animation by itself
    /// (ADR-0641). A time that has come, or that the clock cannot tell, is none: such an animation asks
    /// for the next frame, which the window paces as it does any. Runs each
    /// [`TickDemand`](flui_animation::TickDemand), which may be an application's.
    pub(crate) fn settle_next_tick(&self) {
        // What stands if one of them panics.
        self.sleeps_until.set(None);
        let NextTick::At(at) = self
            .animation_registry_driver
            .animation_registry()
            .next_tick()
        else {
            return;
        };
        let at = flui_foundation::MonotonicClock::epoch(self.clock.source()).checked_add(at);
        self.sleeps_until
            .set(at.filter(|at| *at > self.clock.now()));
    }

    /// Whether a running animation asks this presentation for the next frame, rather than for one at a
    /// later time of its own, until which the window shows it by itself (ADR-0641).
    pub(crate) fn animation_asks_next_frame(&self) -> bool {
        !self.motion_is_paused()
            && self
                .animation_registry_driver
                .animation_registry()
                .has_running()
            && (self.sleeps_until.get()).is_none_or(|until| self.clock.now() >= until)
    }

    /// The instant at which the running animations want a frame, where they want none sooner and a
    /// frame at it serves them: none while this presentation cannot be seen or its sink is full, whose
    /// settlement wakes it, and none while a dropped frame waits for its retry, which ticks them.
    pub(crate) fn tick_served_at(&self) -> Option<Instant> {
        let until = self.sleeps_until.get()?;
        let waits = !self.is_shown()
            || self.motion_is_paused()
            || self.frames_in_flight().is_saturated()
            || self.device_abandoned()
            || self.failure_retry_at().is_some();
        (!waits
            && self
                .animation_registry_driver
                .animation_registry()
                .has_running())
        .then_some(until)
    }

    /// Whether this presentation can draw: it is neither hidden nor closing.
    pub(crate) fn is_shown(&self) -> bool {
        !self.closing_requested.get() && !self.clock.is_hidden()
    }

    /// When the hold on the high refresh rate runs out. A presentation that is
    /// not shown has none: it is released at its next work item instead, so a
    /// deadline nobody can serve never reaches the loop.
    pub(crate) fn frame_rate_hold(&self) -> Option<web_time::Instant> {
        self.is_shown()
            .then(|| self.frame_rate.get().release_at())
            .flatten()
    }

    /// Whether this presentation wants the display's highest refresh rate right
    /// now: an animation runs, raster-side motion tracks are moving, or a pointer is down.
    pub(crate) fn wants_high_frame_rate(&self, frames_enabled: bool) -> bool {
        self.animation_running(frames_enabled)
            || (frames_enabled
                && self.is_shown()
                && (self.tracks_rest().is_some() || self.owes_tracks()))
            || self.gestures.active_pointer_count() != 0
    }

    /// When demand is sustained solely by finite raster-side motion tracks
    /// (no UI-thread animation or active pointer contact), returns the instant
    /// those tracks settle so the governor can re-evaluate and start its hold.
    pub(crate) fn frame_rate_recheck_at(&self, frames_enabled: bool) -> Option<web_time::Instant> {
        if !frames_enabled
            || !self.is_shown()
            || self.animation_running(frames_enabled)
            || self.gestures.active_pointer_count() != 0
            || self.owes_tracks()
        {
            return None;
        }
        match self.tracks_rest() {
            Some(super::TracksRest::At(rest)) => Some(rest),
            _ => None,
        }
    }

    pub(crate) fn motion_policy(&self) -> flui_animation::MotionPolicy {
        self.motion_clock.borrow().policy()
    }

    /// Commits alone: the caller asks for the frame that shows it.
    pub(crate) fn set_motion_override(&self, preference: flui_animation::MotionOverride) {
        self.motion_clock.borrow_mut().set_override(preference);
        let _asked = self.tell_real_time();
    }

    /// Commits alone: the caller asks for the frame that shows it.
    pub(crate) fn set_system_motion(&self, system: flui_platform::MotionPreference) {
        self.motion_clock.borrow_mut().set_system_motion(system);
        let _asked = self.tell_real_time();
    }

    /// Tells the registry whether runs move with the frame clock now
    /// ([`AnimationRegistry::runs_in_real_time`]): after every change of the motion clock's rate or
    /// policy, before the next build reads it. Answers whether a motion waits to hear of it in a
    /// frame.
    pub(super) fn tell_real_time(&self) -> bool {
        let real_time = self.motion_clock.borrow().runs_in_real_time();
        self.animation_registry_driver.set_real_time(real_time)
    }

    pub(crate) fn apply_motion(
        &self,
        request: flui_protocol::clock::ClockRequest,
    ) -> Result<(flui_protocol::clock::ClockState, bool), flui_animation::InvalidPlaybackRate> {
        let rate = request
            .rate
            .map(flui_animation::PlaybackRate::try_new)
            .transpose()?;
        let mut clock = self.motion_clock.borrow_mut();
        let old_rate = clock.rate();
        let old_time = clock.now();
        if let Some(rate) = rate {
            clock.set_rate(rate);
        }
        if let Some(step_ms) = request.step_ms {
            clock.step(Duration::from_millis(step_ms));
        }
        let demand = clock.now() != old_time || (clock.rate() != old_rate && !clock.is_paused());
        let state = flui_protocol::clock::ClockState::new(
            clock.rate().get(),
            clock.now().as_duration().as_secs_f64() * 1000.0,
        );
        drop(clock);
        let waits = self.tell_real_time();
        Ok((state, demand || waits))
    }

    /// The motion clock's rate other than its own, while a lease set one.
    pub(crate) fn leased_motion_rate(&self) -> Option<flui_animation::PlaybackRate> {
        let rate = self.motion_clock.borrow().rate();
        (rate != flui_animation::PlaybackRate::NORMAL).then_some(rate)
    }

    /// Puts the motion clock back at its own rate, as the end of the lease that set another
    /// does: whether it ran at another.
    pub(crate) fn restore_own_motion_rate(&self) -> bool {
        let mut clock = self.motion_clock.borrow_mut();
        let other = clock.rate() != flui_animation::PlaybackRate::NORMAL;
        if other {
            clock.set_rate(flui_animation::PlaybackRate::NORMAL);
        }
        drop(clock);
        other | self.tell_real_time()
    }

    /// This presentation's own physical-time produce-gate state machine
    /// See [`FrameClock`]'s own doc for the produce decision
    /// it makes.
    #[must_use]
    pub(crate) fn clock(&self) -> &FrameClock {
        &self.clock
    }
}
