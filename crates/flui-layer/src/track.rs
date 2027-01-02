//! Analytic motion tracks (ADR-0439): a value's whole motion stated once, as a pure function of
//! time that the raster side samples at each of its ticks and the hit test at an event's time.
//!
//! A track holds no state that changes. Whoever states it (a render object, on the UI thread)
//! owns it; everyone else evaluates it, so two readers at one time read one value without a
//! lock between them.

mod bezier;
mod blur;
mod clip;
mod color;
mod decoration;
mod lens;
mod line;
mod mesh;
mod path;
mod phase_keys;
mod repeat;
mod runs;
mod scroll;
mod spring;
mod transform;

use std::num::NonZeroU64;
use std::time::Duration;

use flui_foundation::{FrameStamp, MonotonicClock};

pub use bezier::{CubicBezier, CubicBezierTrack};
pub use blur::BlurTrack;
pub(crate) use clip::difference;
pub use clip::{ClipMotion, ClipTrack, inset_shape};
pub use color::ColorTrack;
pub use decoration::DecorationTrack;
pub use lens::{LensMix, LensTrack};
pub use line::{LineFigure, LineTrack, LitLine, LitPart};
pub use mesh::MeshTrack;
pub use path::PathTrack;
pub use phase_keys::{PhaseKeys, PhaseLeg};
pub use repeat::RepeatTrack;
pub use scroll::{ScrollRange, ScrollTrack, StaysWithin};
pub use spring::{Spring, SpringTrack};
pub use transform::TransformTrack;
pub(crate) use transform::{Moves, scaled_about};

/// A time on the frame clock: nanoseconds since the clock's epoch
/// ([`MonotonicClock::epoch`]), the numbering an input event's time uses (ADR-0207 §2).
///
/// A track's start, a raster tick and a pointer event's time are all this one type, so a hit
/// test at an event's time and the frame on screen at that time evaluate a track at the same
/// number.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::TrackTime;
///
/// let start = TrackTime::from_nanos(1_000_000);
/// let later = start.saturating_add(Duration::from_millis(8));
/// assert_eq!(later.as_nanos(), 9_000_000);
/// assert!(later < TrackTime::REST);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TrackTime(u64);

impl TrackTime {
    /// The clock's epoch.
    pub const ZERO: Self = Self(0);

    /// After every track has come to rest: what a reader that names no time evaluates at, so
    /// it reads each track's resting value.
    pub const REST: Self = Self(u64::MAX);

    /// The time `nanos` nanoseconds after the clock's epoch.
    #[must_use]
    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    /// The time `elapsed` after the clock's epoch; past the end of the timeline it is the end.
    #[must_use]
    pub fn since_epoch(elapsed: Duration) -> Self {
        Self(u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX))
    }

    /// `clock`'s reading now.
    #[must_use]
    pub fn now(clock: &dyn MonotonicClock) -> Self {
        Self::since_epoch(clock.now().saturating_duration_since(clock.epoch()))
    }

    /// Nanoseconds since the clock's epoch.
    #[must_use]
    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// The time `duration` later; past the end of the timeline it is the end.
    #[must_use]
    pub fn saturating_add(self, duration: Duration) -> Self {
        let nanos = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        Self(self.0.saturating_add(nanos))
    }

    /// The time from `earlier` to `self`, zero when `earlier` is the later one.
    #[must_use]
    pub const fn saturating_duration_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    /// Seconds from `earlier` to `self`, zero when `earlier` is the later one.
    fn seconds_since(self, earlier: Self) -> f64 {
        self.saturating_duration_since(earlier).as_secs_f64()
    }
}

/// A value and its rate of change, in the value's units per second.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a motion at one time has a value and a velocity"
)]
pub struct TrackSample {
    /// The value.
    pub value: f64,
    /// The value's rate of change, per second.
    pub velocity: f64,
}

impl TrackSample {
    /// `value`, holding still.
    #[must_use]
    pub const fn resting(value: f64) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    fn is_finite(self) -> bool {
        self.value.is_finite() && self.velocity.is_finite()
    }
}

/// Why a track could not be stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TrackError {
    /// A value, a velocity or a parameter is not finite.
    #[error("a track's values and parameters are finite")]
    NonFinite,
    /// A spring's mass, stiffness and damping are positive: one that is not damped never
    /// rests.
    #[error("a spring's mass, stiffness and damping are positive")]
    SpringParameters,
    /// A rest distance is positive.
    #[error("a track's rest distance is positive")]
    RestDistance,
    /// A curve's control points lie at `x` in `0.0..=1.0`, so it has one value at each time.
    #[error("a curve's control points lie at x in 0.0..=1.0")]
    CurveControls,
    /// A curve's track lasts longer than no time.
    #[error("a curve's track has a duration above zero")]
    Duration,
    /// The two meshes of a run have other numbers of columns or rows.
    #[error("the meshes a track goes between have the same columns and rows")]
    Grid,
    /// The weight an old mesh, lens or decoration fades out by goes from one, as the new one is sent for, to zero.
    #[error("a fade is at one when the new value is sent, and rests at zero")]
    Fade,
    /// The legs of a round of keys end in order, within the round, and are at most 16.
    #[error("at most 16 legs end in order at phases in 0.0..=1.0")]
    Keys,
    /// A line is lit in one or two parts, and is as long and as wide as a number above zero.
    #[error("a line of a length and a width above zero is lit in one or two parts")]
    Line,
    /// The track comes to rest past the end of the timeline.
    #[error("the track rests past the end of the timeline")]
    NeverRests,
}

/// One value's motion from a start to a rest, or without end, as a pure function of time
/// (ADR-0439 §1).
///
/// Before its start it holds its first value; from the time it settles
/// ([`settles_at`](Self::settles_at)) it holds its resting value exactly, with no velocity. A
/// [`RepeatTrack`] settles at the end of the timeline, which is never.
/// Both readers of a track (the raster side at a tick, the hit test at an event's time) call
/// [`evaluate`](Self::evaluate), which reads nothing but the track and the time.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::{MotionTrack, Spring, SpringTrack, TrackTime};
///
/// let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0)?;
/// let start = TrackTime::from_nanos(0);
/// let track = MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, 100.0, 0.5)?);
///
/// let mid = track.evaluate(start.saturating_add(Duration::from_millis(50)));
/// assert!(mid.value > 0.0 && mid.value < 100.0);
/// assert!(mid.velocity > 0.0);
///
/// let rested = track.evaluate(track.settles_at());
/// assert_eq!((rested.value, rested.velocity), (100.0, 0.0));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum MotionTrack {
    /// A damped spring's exact response.
    Spring(SpringTrack),
    /// A cubic Bézier easing over a fixed duration.
    CubicBezier(CubicBezierTrack),
    /// A motion that repeats without end.
    Repeat(RepeatTrack),
}

impl MotionTrack {
    /// The value and its velocity at `at`.
    #[must_use]
    pub fn evaluate(&self, at: TrackTime) -> TrackSample {
        match self {
            Self::Spring(track) => track.evaluate(at),
            Self::CubicBezier(track) => track.evaluate(at),
            Self::Repeat(track) => track.evaluate(at),
        }
    }

    /// The first time from which the track holds its resting value; [`TrackTime::REST`] for one that
    /// never does.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        match self {
            Self::Spring(track) => track.settles_at(),
            Self::CubicBezier(track) => track.settles_at(),
            Self::Repeat(track) => track.settles_at(),
        }
    }

    /// Whether the track holds its resting value at `at`.
    #[must_use]
    pub fn is_settled(&self, at: TrackTime) -> bool {
        at >= self.settles_at()
    }

    /// The value the track comes to rest at, and the one it starts from where it never does.
    #[must_use]
    pub fn rest(&self) -> f64 {
        match self {
            Self::Spring(track) => track.rest(),
            Self::CubicBezier(track) => track.rest(),
            Self::Repeat(track) => track.rest(),
        }
    }

    /// The least and the greatest value of the whole motion, its first and its resting value
    /// included: every [`evaluate`](Self::evaluate) answers one between them. They are a spring's
    /// own; a curve that took over a velocity may stay short of them.
    #[must_use]
    pub fn extent(&self) -> (f64, f64) {
        match self {
            Self::Spring(track) => track.extent(),
            Self::CubicBezier(track) => track.extent(),
            Self::Repeat(track) => track.extent(),
        }
    }

    /// The same motion with every value and velocity multiplied by `factor`, at rest within
    /// `rest_distance` of its scaled rest: a track stated in one unit (a fraction of a size)
    /// drawn in another (logical pixels). A spring's settle time is computed again for
    /// `rest_distance`; a curve's is its duration and stays.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a factor or a scaled value that is not finite, and as
    /// [`SpringTrack::try_released`] for the rest distance of a spring.
    pub fn try_scaled(&self, factor: f64, rest_distance: f64) -> Result<Self, TrackError> {
        if !factor.is_finite() {
            return Err(TrackError::NonFinite);
        }
        match self {
            Self::Spring(track) => track.try_scaled(factor, rest_distance).map(Self::Spring),
            Self::CubicBezier(track) => track.try_scaled(factor).map(Self::CubicBezier),
            Self::Repeat(track) => track.try_scaled(factor).map(Self::Repeat),
        }
    }

    /// The track that takes this one's place at `at` and goes to `to`: it starts from this
    /// track's value and velocity at `at`, so neither jumps (ADR-0439 §3), and keeps this
    /// one's spring or curve. A motion without end arrives there a period later.
    ///
    /// # Errors
    /// `to` is not finite, or the new track rests past the end of the timeline.
    pub fn try_retarget(&self, at: TrackTime, to: f64) -> Result<Self, TrackError> {
        let from = self.evaluate(at);
        match self {
            Self::Spring(track) => track.try_continuing(at, from, to).map(Self::Spring),
            Self::CubicBezier(track) => track.try_continuing(at, from, to).map(Self::CubicBezier),
            Self::Repeat(track) => track.try_ending(at, from, to).map(Self::CubicBezier),
        }
    }
}

impl From<SpringTrack> for MotionTrack {
    fn from(track: SpringTrack) -> Self {
        Self::Spring(track)
    }
}

impl From<RepeatTrack> for MotionTrack {
    fn from(track: RepeatTrack) -> Self {
        Self::Repeat(track)
    }
}

impl From<CubicBezierTrack> for MotionTrack {
    fn from(track: CubicBezierTrack) -> Self {
        Self::CubicBezier(track)
    }
}

/// The times the raster side samples a scene's tracks at: `anchor`, then every `interval`
/// after it (ADR-0439 §3).
///
/// The UI side states it with the frame: the frame's own time, which its animations show, the
/// display's refresh interval, and when the frame is seen ([`seen_at`](Self::seen_at)). A
/// picture is as far behind the refresh it is seen at as the frame is behind its own, so the
/// tracks move on by whole refreshes beside the frame's animations, whenever within a refresh
/// it is drawn. The UI side maps an event's time to the same tick
/// ([`tick_drawn_at`](Self::tick_drawn_at)), so a hit test reads the track as it is drawn.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::{TrackCadence, TrackTime};
///
/// let anchor = TrackTime::from_nanos(1_000);
/// let cadence = TrackCadence::try_new(anchor, Duration::from_nanos(100)).expect("an interval");
/// assert_eq!(cadence.tick_drawn_at(TrackTime::from_nanos(1_250)).as_nanos(), 1_200);
/// assert_eq!(cadence.tick_after(TrackTime::from_nanos(1_200)).as_nanos(), 1_300);
/// assert_eq!(cadence.tick_drawn_at(TrackTime::ZERO), anchor);
///
/// // A frame seen three refreshes after its time is drawn as of its time until then.
/// let cadence = cadence.seen_at(TrackTime::from_nanos(1_300));
/// assert_eq!(cadence.tick_drawn_at(TrackTime::from_nanos(1_250)), anchor);
/// assert_eq!(cadence.tick_drawn_at(TrackTime::from_nanos(1_300)).as_nanos(), 1_100);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackCadence {
    anchor: TrackTime,
    interval: NonZeroU64,
    /// How long after its own time each tick is drawn from: nothing for a frame seen within
    /// an interval of its time.
    held: u64,
}

impl TrackCadence {
    /// The most intervals a tick is held for. A frame said to be seen later than one more
    /// than that would hold its tracks still for as long.
    const MOST_HELD: u64 = 4;

    /// Ticks at `anchor` and every `interval` after it, for a frame seen within one of them;
    /// `None` for an interval of no time or one past the end of the timeline.
    #[must_use]
    pub fn try_new(anchor: TrackTime, interval: Duration) -> Option<Self> {
        let interval = NonZeroU64::new(u64::try_from(interval.as_nanos()).ok()?)?;
        Some(Self {
            anchor,
            interval,
            held: 0,
        })
    }

    /// The frame at the anchor is seen at `seen`: a picture drawn before then is that frame, and
    /// one drawn within an interval from then on is seen an interval later.
    #[must_use]
    pub const fn seen_at(mut self, seen: TrackTime) -> Self {
        let interval = self.interval.get();
        let held = seen
            .0
            .saturating_sub(self.anchor.0)
            .saturating_sub(interval);
        let most = interval.saturating_mul(Self::MOST_HELD);
        self.held = if held < most { held } else { most };
        self
    }

    /// The first tick: the time of the frame the cadence was stated with.
    #[must_use]
    pub const fn anchor(&self) -> TrackTime {
        self.anchor
    }

    /// The time between two ticks.
    #[must_use]
    pub const fn interval(&self) -> Duration {
        Duration::from_nanos(self.interval.get())
    }

    /// The tick a picture drawn at `now` shows; the first one until its frame is seen.
    #[must_use]
    pub const fn tick_drawn_at(&self, now: TrackTime) -> TrackTime {
        let since = now
            .0
            .saturating_sub(self.held)
            .saturating_sub(self.anchor.0);
        TrackTime(self.anchor.0 + since / self.interval.get() * self.interval.get())
    }

    /// The first tick after the time `at`; the end of the timeline when none is left.
    #[must_use]
    pub const fn tick_after(&self, at: TrackTime) -> TrackTime {
        if at.0 < self.anchor.0 {
            return self.anchor;
        }
        let since = at.0 - self.anchor.0;
        TrackTime(
            (self.anchor.0 + since / self.interval.get() * self.interval.get())
                .saturating_add(self.interval.get()),
        )
    }

    /// From when on `tick` is drawn: its own time, later by as much as a tick is held.
    #[must_use]
    pub const fn drawn_from(&self, tick: TrackTime) -> TrackTime {
        TrackTime(tick.0.saturating_add(self.held))
    }

    /// From when on a picture shows a track that settles at `settles` at rest: from when the
    /// first tick at or after that time is drawn, or the anchor where the first one is. Until
    /// then the picture is one of the track on its way, though its time has come.
    #[must_use]
    pub const fn shows_rest_from(&self, settles: TrackTime) -> TrackTime {
        if settles.0 <= self.anchor.0 {
            return self.anchor;
        }
        self.drawn_from(self.tick_after(TrackTime(settles.0 - 1)))
    }

    /// The ticks nobody saw of a scene that was drawn at `before` and next at `at`, its last
    /// track settling at `settles`: one tick lies an interval after another, and a draw stands
    /// for the tick nearest to it, since a display's refreshes are not on the grid of the anchor.
    #[must_use]
    pub const fn passed_over(&self, before: TrackTime, at: TrackTime, settles: TrackTime) -> u64 {
        let interval = self.interval.get();
        let steps = (at.0.saturating_sub(before.0)).saturating_add(interval / 2) / interval;
        let moving = settles.0.saturating_sub(before.0).div_ceil(interval);
        (if steps < moving { steps } else { moving }).saturating_sub(1)
    }
}

/// The raster side drew a scene at a tick at which its tracks have come to rest, all but those that
/// repeat without end (ADR-0439 §6).
///
/// The UI side does not wait for it to know when a track rests: it reads
/// [`MotionTrack::settles_at`], the same number the raster side stops at. The report says the
/// screen now shows them at rest, for a reader of what is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrackSettled {
    /// The frame whose tracks came to rest, the newest the slot drew: an owner that has sent
    /// a later one since reads a report of a scene it replaced.
    pub frame: FrameStamp,
    /// The tick the frame was sampled at: each track that settles does by then.
    pub at: TrackTime,
}

impl TrackSettled {
    /// Tracks of `frame` came to rest at the tick `at`.
    #[must_use]
    pub const fn new(frame: FrameStamp, at: TrackTime) -> Self {
        Self { frame, at }
    }
}

/// How a window's motion tracks moved on without a scene of its own: a tick is a draw of the
/// scene the window shows at a later time of its tracks (ADR-0439 §3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrackTicks {
    /// The ticks the window presented.
    pub shown: u64,
    /// The ticks of the cadence between two draws of the window that show tracks, each a tick or
    /// a frame with a scene of its own, that were not drawn while a track moved.
    pub passed_over: u64,
}

impl TrackTicks {
    /// `shown` ticks presented and `passed_over` not drawn.
    #[must_use]
    pub const fn new(shown: u64, passed_over: u64) -> Self {
        Self { shown, passed_over }
    }

    /// Both counts together.
    #[must_use]
    pub const fn and(self, other: Self) -> Self {
        Self {
            shown: self.shown.saturating_add(other.shown),
            passed_over: self.passed_over.saturating_add(other.passed_over),
        }
    }

    /// What was counted after `earlier`.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Self {
        Self {
            shown: self.shown.saturating_sub(earlier.shown),
            passed_over: self.passed_over.saturating_sub(earlier.passed_over),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red-check: count a tick drawn a little late as one passed over.
    /// ```diff
    /// src/track.rs
    /// -        let steps = (at.0.saturating_sub(before.0)).saturating_add(interval / 2) / interval;
    /// +        let steps = at.0.saturating_sub(before.0).div_ceil(interval);
    /// ```
    ///
    /// Red-check: count none passed over.
    /// ```diff
    /// src/track.rs
    /// -        (if steps < moving { steps } else { moving }).saturating_sub(1)
    /// +        0
    /// ```
    ///
    /// Red-check: leave the settle time out of [`TrackCadence::passed_over`], and refreshes of a scene
    /// at rest count as missed.
    /// ```diff
    /// src/track.rs
    /// -        (if steps < moving { steps } else { moving }).saturating_sub(1)
    /// +        steps.saturating_sub(1)
    /// ```
    #[test]
    fn ticks_that_came_between_two_draws_of_a_moving_scene_are_passed_over() {
        let at = TrackTime::from_nanos;
        let cadence = TrackCadence::try_new(at(100), Duration::from_nanos(8)).expect("an interval");
        let passed = |before, now| cadence.passed_over(at(before), at(now), at(160));
        assert_eq!(passed(100, 108), 0);
        // A frame's own time, a little after the refresh.
        assert_eq!(passed(108, 119), 0);
        assert_eq!(passed(119, 148), 3);
        assert_eq!(passed(148, 148), 0, "drawn twice at one time");
        assert_eq!(passed(148, 164), 1, "at 156; it rests from 160 on");
        assert_eq!(passed(148, 9_000), 1, "none is missed at rest");
        assert_eq!(cadence.passed_over(at(148), at(9_000), at(164)), 1);
    }

    #[test]
    fn a_span_counts_the_ticks_after_its_start() {
        let ticks = |shown, passed_over| TrackTicks { shown, passed_over };
        assert_eq!(ticks(5, 4).since(ticks(3, 4)), ticks(2, 0));
        assert_eq!(ticks(3, 4).and(ticks(2, 1)), ticks(5, 5));
    }

    #[test]
    fn a_time_before_the_anchor_reads_the_first_tick() {
        let cadence = TrackCadence::try_new(TrackTime::from_nanos(500), Duration::from_nanos(8))
            .expect("an interval");
        assert_eq!(
            cadence.tick_drawn_at(TrackTime::from_nanos(3)),
            cadence.anchor()
        );
        assert_eq!(
            cadence.tick_after(TrackTime::from_nanos(3)),
            cadence.anchor()
        );
        assert_eq!(cadence.tick_after(TrackTime::REST), TrackTime::REST);
        assert!(TrackCadence::try_new(TrackTime::ZERO, Duration::ZERO).is_none());
    }

    /// A frame drawn late within its time shows what one drawn at once does, and the ticks after
    /// it go on from the refresh that shows it, each as far behind its own.
    #[test]
    fn a_frame_shows_its_own_time_until_it_is_seen() {
        let at = |nanos| TrackTime::from_nanos(nanos);
        let one = TrackCadence::try_new(at(500), Duration::from_nanos(8)).expect("an interval");
        for (seen, held) in [
            // Within an interval, or before the frame: as a cadence that says nothing.
            (0, 0),
            (507, 0),
            (508, 0),
            (516, 8),
            // The frame's time need not be on a refresh.
            (521, 13),
            // No plan is that long.
            (5_000, 32),
        ] {
            let cadence = one.seen_at(at(seen));
            for (now, tick) in [(500, 500), (507, 500), (508, 508), (515, 508), (516, 516)] {
                assert_eq!(
                    cadence.tick_drawn_at(at(now + held)),
                    at(tick),
                    "{seen}, {now}"
                );
                assert_eq!(cadence.drawn_from(at(tick)), at(tick + held), "{seen}");
            }
            assert_eq!(cadence.tick_drawn_at(at(500)), at(500), "{seen}");
        }
    }

    /// A track that settles between two ticks is drawn on its way until the later one is, one
    /// that settles on a tick until that one is, and one at rest by the frame is never drawn on
    /// its way, however late the frame is seen.
    #[test]
    fn a_picture_shows_a_rest_from_the_tick_after_it() {
        let at = |nanos| TrackTime::from_nanos(nanos);
        let cadence = TrackCadence::try_new(at(500), Duration::from_nanos(8)).expect("an interval");
        for seen in [500, 516] {
            let cadence = cadence.seen_at(at(seen));
            for settles in [3, 500, 501, 508, 509] {
                let first = (500..600).find(|now| cadence.tick_drawn_at(at(*now)) >= at(settles));
                let from = cadence.shows_rest_from(at(settles));
                assert_eq!(Some(from), first.map(at), "{settles}, seen at {seen}");
            }
        }
        assert_eq!(cadence.shows_rest_from(TrackTime::REST), TrackTime::REST);
    }
}
