//! The motion of an implicit widget whose value the raster side can draw by itself: stated once
//! as a motion track (ADR-0439 §2) where it can be, run on the UI thread where it cannot.

use std::cell::Cell;
use std::time::Duration;

use flui_animation::__runtime::{Reversal, Turn, Underway, stage_turn};
use flui_animation::{
    AnimatedValueView, AnimationError, AnimationRegistry, AnimationRegistryUpdate, AnimationVector,
    MotionSpec, MotionUpdate, MotionValue, SharedCurve, SpringDescription,
};
use flui_foundation::geometry::{Corners, Edges};
use flui_layer::{
    ClipMotion, ColorTrack, CubicBezier, CubicBezierTrack, MotionTrack, Spring, SpringTrack,
    TrackError, TrackSample, TrackTime,
};
use flui_objects::{InsetClip, TranslationFraction};
use flui_painting::styling::Color;
use flui_scheduler::ClockSource;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::LifecycleContext;

use super::implicitly_animated::ImplicitMotion;

/// How close to rest, in units of the value, a spring is stated to come: the render object
/// draws it at rest within half a device pixel of its own size instead.
const TRACK_REST: f64 = 1e-4;

/// A value whose run the raster side draws by a [`MotionTrack`] a component.
pub(crate) trait TrackedValue: MotionValue<Vector: std::fmt::Debug> + 'static {
    /// The tracks, as the render object takes them.
    type Track: Clone + std::fmt::Debug;

    /// The tracks `lay` states, asked for each component of the vector in order.
    fn lay(
        lay: impl FnMut(usize) -> Result<MotionTrack, TrackError>,
    ) -> Result<Self::Track, TrackError>;

    /// Hands out the track of each component with its index.
    fn read(track: &Self::Track, each: impl FnMut(usize, &MotionTrack));
}

impl TrackedValue for f64 {
    type Track = MotionTrack;

    fn lay(
        mut lay: impl FnMut(usize) -> Result<MotionTrack, TrackError>,
    ) -> Result<Self::Track, TrackError> {
        lay(0)
    }

    fn read(track: &Self::Track, mut each: impl FnMut(usize, &MotionTrack)) {
        each(0, track);
    }
}

impl TrackedValue for TranslationFraction {
    /// Across and down.
    type Track = (MotionTrack, MotionTrack);

    fn lay(
        mut lay: impl FnMut(usize) -> Result<MotionTrack, TrackError>,
    ) -> Result<Self::Track, TrackError> {
        Ok((lay(0)?, lay(1)?))
    }

    fn read((across, down): &Self::Track, mut each: impl FnMut(usize, &MotionTrack)) {
        each(0, across);
        each(1, down);
    }
}

impl TrackedValue for InsetClip {
    type Track = ClipMotion;

    fn lay(
        mut lay: impl FnMut(usize) -> Result<MotionTrack, TrackError>,
    ) -> Result<Self::Track, TrackError> {
        Ok(ClipMotion::new(
            Edges::new(lay(0)?, lay(1)?, lay(2)?, lay(3)?),
            Corners::new(lay(4)?, lay(5)?, lay(6)?, lay(7)?),
        ))
    }

    fn read(track: &Self::Track, mut each: impl FnMut(usize, &MotionTrack)) {
        for (component, track) in track.tracks().enumerate() {
            each(component, track);
        }
    }
}

impl TrackedValue for Color {
    type Track = ColorTrack;

    /// The vector of a colour is what a [`ColorTrack`] takes: premultiplied Oklab.
    fn lay(
        mut lay: impl FnMut(usize) -> Result<MotionTrack, TrackError>,
    ) -> Result<Self::Track, TrackError> {
        Ok(ColorTrack::new([lay(0)?, lay(1)?, lay(2)?, lay(3)?]))
    }

    fn read(track: &Self::Track, mut each: impl FnMut(usize, &MotionTrack)) {
        for (component, track) in track.components().iter().enumerate() {
            each(component, track);
        }
    }
}

/// The owner of one implicitly animated value, for a widget over
/// `RenderAnimatedTransform`, `RenderAnimatedOpacity`, `RenderAnimatedBlur`,
/// `RenderAnimatedBackdropBlur` or `RenderAnimatedClip`, and for the colour of a
/// `RenderContainer` or of a painter ([`ColorMotion`](super::ColorMotion)).
///
/// A new target is stated as a track, with the animation held at that target, when its motion
/// has a closed form the raster side evaluates (a spring, a [`Cubic`](flui_animation::Cubic)
/// curve, [`Linear`](flui_animation::Linear)) and a run started now would move with the frame
/// clock ([`AnimationRegistry::runs_in_real_time`]). Otherwise the animation runs, by the same
/// formulas: reduced motion lands at once, a paused or slowed clock moves the value as it moves,
/// and a muted subtree draws nothing new.
#[derive(Debug)]
pub(crate) struct TrackedMotion<T: TrackedValue> {
    animation: ImplicitMotion<T>,
    /// The UI runtime's clock, whose epoch a track's times count from; `None` in a tree bound
    /// to no runtime.
    clock: Option<ClockSource>,
    animation_registry: Option<AnimationRegistry>,
    /// The run stated last, kept after it settles until the animation runs instead or
    /// [`settle`](Self::settle) lets go of it.
    run: Option<TrackedRun<T>>,
}

/// A run stated as a track.
#[derive(Debug)]
struct TrackedRun<T: TrackedValue> {
    track: T::Track,
    motion: MotionSpec,
    start: TrackTime,
    reversal: Reversal<T::Vector>,
}

/// What takes the place of a run, a track or none where the animation runs, once the update that
/// stages it is admitted.
#[must_use = "the run stays as it was until this is committed"]
pub(crate) struct StagedRun<'owners, T: TrackedValue> {
    slot: &'owners mut Option<TrackedRun<T>>,
    next: Option<TrackedRun<T>>,
}

impl<T: TrackedValue> StagedRun<'_, T> {
    pub(crate) fn commit(self) {
        *self.slot = self.next;
    }
}

impl<T: TrackedValue> TrackedRun<T> {
    fn settles_at(&self) -> TrackTime {
        let mut rests = TrackTime::ZERO;
        T::read(&self.track, |_, track| {
            rests = rests.max(track.settles_at());
        });
        rests
    }

    /// The run as it stands at `now`.
    fn underway(&self, now: TrackTime) -> Underway<'_, T::Vector> {
        let zero = T::Vector::ZERO;
        let (mut value, mut velocity, mut target) = (zero, zero, zero);
        T::read(&self.track, |component, track| {
            let sample = track.evaluate(now);
            value.as_mut()[component] = sample.value;
            velocity.as_mut()[component] = sample.velocity;
            target.as_mut()[component] = track.rest();
        });
        let rests = self.settles_at();
        Underway {
            value,
            velocity,
            target,
            motion: &self.motion,
            reversal: self.reversal,
            deadline: matches!(self.motion, MotionSpec::Curve { .. })
                .then(|| rests.saturating_duration_since(self.start)),
            elapsed: now.saturating_duration_since(self.start),
            settled: now >= rests,
        }
    }
}

impl<T: TrackedValue> TrackedMotion<T> {
    /// At rest at `initial`, as [`ImplicitMotion::new`].
    pub(crate) fn new(
        label: &'static str,
        initial: T,
        fallback: T,
        motion: &MotionSpec,
        ctx: &dyn LifecycleContext,
    ) -> Self {
        let animation = ImplicitMotion::new(label, initial, fallback, motion);
        Self::over(animation, clock_of(ctx))
    }

    /// `animation`, whose runs may be stated on `clock` ([`clock_of`]).
    pub(crate) fn over(animation: ImplicitMotion<T>, clock: Option<ClockSource>) -> Self {
        Self {
            animation,
            clock,
            animation_registry: None,
            run: None,
        }
    }

    /// Follow the ambient clock: call from `init_state` and `did_change_dependencies`.
    pub(crate) fn bind(&mut self, ctx: &dyn LifecycleContext) {
        self.bind_to(AnimationRegistryScope::maybe_of(ctx));
    }

    /// Follow `animation_registry`, the ambient clock of the widget.
    pub(crate) fn bind_to(&mut self, animation_registry: Option<AnimationRegistry>) {
        self.animation.bind_to(animation_registry.as_ref());
        self.animation_registry = animation_registry;
    }

    /// Stages what [`bind`](Self::bind) does in an `update` of several values, which all follow
    /// `animation_registry` before the first of its callbacks runs.
    pub(crate) fn stage_binding<'owners>(
        &'owners mut self,
        update: &mut AnimationRegistryUpdate<'owners>,
        animation_registry: Option<AnimationRegistry>,
    ) {
        update.rebind(self.animation.owner_mut(), animation_registry.as_ref());
        self.animation_registry = animation_registry;
    }

    /// State runs on `clock` from now on ([`clock_of`]).
    pub(crate) fn set_clock(&mut self, clock: Option<ClockSource>) {
        self.clock = clock;
    }

    /// Lets go of a run drawn to its end by `at`: the animation rests at its target. Returns
    /// whether no run is left.
    pub(crate) fn settle(&mut self, at: TrackTime) -> bool {
        if (self.run.as_ref()).is_some_and(|run| run.settles_at() <= at) {
            self.run = None;
        }
        self.run.is_none()
    }

    /// The value shown now; at rest the target itself, not what its vector rounds to.
    pub(crate) fn value(&self) -> T {
        match &self.run {
            Some(run) => T::from_vector(run.underway(self.now()).value),
            None => self.animation.value(),
        }
    }

    /// The value the motion goes to.
    pub(crate) fn target(&self) -> &T {
        self.animation.target()
    }

    /// The track that draws the value in place of [`stream`](Self::stream), for the render
    /// object.
    pub(crate) fn track(&self) -> Option<T::Track> {
        self.run.as_ref().map(|run| run.track.clone())
    }

    /// The animation's value: what is shown where no track draws it, and otherwise the value
    /// the track rests at.
    pub(crate) fn stream(&self) -> AnimatedValueView<T> {
        self.animation.stream()
    }

    /// Move toward `target` from the value and the velocity shown now; returns whether the
    /// motion admitted it, a refused one leaving the motion as it was. The same target under
    /// the same motion leaves the run alone. A run turned back is shortened, and one whose
    /// curve alone changes keeps the time of its arrival, also where a track takes over from
    /// the animation or the animation from a track ([`Underway::turn`]); the second shows the
    /// value it starts from for one frame more, since an idle animation starts with the next.
    pub(crate) fn retarget(&mut self, target: T, motion: &MotionSpec) -> bool {
        let label = self.animation.label();
        let staged = Cell::new(None);
        let result = MotionUpdate::run_with(
            |update| {
                staged.set(self.stage(update, target, motion)?);
                Ok(())
            },
            || {
                if let Some(staged) = staged.take() {
                    staged.commit();
                }
            },
        );
        if let Err(error) = &result {
            tracing::warn!(%error, label, "implicit motion refused; retaining the published run");
        }
        result.is_ok()
    }

    /// Stages what [`retarget`](Self::retarget) does in an `update` of several values, which
    /// commits what is answered once it is admitted; `None` where the run stays as it is.
    ///
    /// # Errors
    /// Where the animation refuses the motion, and with it the update.
    pub(crate) fn stage<'owners>(
        &'owners mut self,
        update: &mut MotionUpdate<'owners>,
        target: T,
        motion: &MotionSpec,
    ) -> Result<Option<StagedRun<'owners, T>>, AnimationError> {
        let now = self.now();
        let goal = target.to_vector();
        let turn = self.underway(now).turn(goal, motion);
        let next = turn.and_then(|turn| self.lay(turn, goal, motion, now));
        let owner = self.animation.owner_mut();
        match (turn, &self.run) {
            (None, Some(_)) => return Ok(None),
            _ if next.is_some() => update.snap_to(owner, target)?,
            (Some(turn), Some(_)) => stage_turn(update, owner, turn, target, motion.clone())?,
            (_, None) => update.retarget(owner, target, motion.clone())?,
        }
        Ok(Some(StagedRun {
            slot: &mut self.run,
            next,
        }))
    }

    pub(crate) fn dispose(&mut self) {
        self.animation.dispose();
    }

    /// Stages [`dispose`](Self::dispose) in an `update` of several values.
    pub(crate) fn stage_disposal<'owners>(&'owners mut self, update: &mut MotionUpdate<'owners>) {
        update.dispose(self.animation.owner_mut());
    }

    fn now(&self) -> TrackTime {
        self.clock
            .as_ref()
            .map_or(TrackTime::REST, |clock| TrackTime::now(clock))
    }

    /// The run that draws the value: the track where there is one, else the animation.
    fn underway(&self, now: TrackTime) -> Underway<'_, T::Vector> {
        match &self.run {
            Some(run) => run.underway(now),
            None => self.animation.underway(),
        }
    }

    /// Whether a run may be stated as a track now ([`AnimationRegistry::runs_in_real_time`]).
    fn runs_in_real_time(&self) -> bool {
        self.clock.is_some()
            && self
                .animation_registry
                .as_ref()
                .is_some_and(AnimationRegistry::runs_in_real_time)
    }

    /// The run from `turn` to `goal` as a track that starts at `now`; `None` where the
    /// animation is to run it, or refuse it.
    fn lay(
        &self,
        turn: Turn<T::Vector>,
        goal: T::Vector,
        motion: &MotionSpec,
        now: TrackTime,
    ) -> Option<TrackedRun<T>> {
        if !self.runs_in_real_time() {
            return None;
        }
        let form = match motion {
            MotionSpec::Spring(spring) => Form::Spring(*spring),
            MotionSpec::Curve { duration, curve } => {
                Form::Curve(bezier(curve)?, turn.length(*duration)?)
            }
            _ => return None,
        };
        let track = T::lay(|component| {
            let from = TrackSample {
                value: turn.value.as_ref()[component],
                velocity: turn.velocity.as_ref()[component],
            };
            form.track(now, from, goal.as_ref()[component])
        });
        match track {
            Ok(track) => Some(TrackedRun {
                track,
                motion: motion.clone(),
                start: now,
                reversal: turn.reversal,
            }),
            Err(error) => {
                tracing::debug!(%error, "a motion the raster side cannot draw runs as an animation");
                None
            }
        }
    }
}

/// The UI runtime's clock, whose epoch a track's times count from; `None` in a tree bound to no
/// runtime.
pub(crate) fn clock_of(ctx: &dyn LifecycleContext) -> Option<ClockSource> {
    ctx.timer().map(|timer| timer.clock().clone())
}

/// The run by `motion` from `from` to `to` that starts at `start`, where the raster side evaluates it.
pub(crate) fn raster_track(
    motion: &MotionSpec,
    start: TrackTime,
    from: TrackSample,
    to: f64,
) -> Option<MotionTrack> {
    let form = match motion {
        MotionSpec::Spring(spring) => Form::Spring(*spring),
        MotionSpec::Curve { duration, curve } => Form::Curve(bezier(curve)?, *duration),
        _ => return None,
    };
    form.track(start, from, to).ok()
}

/// A motion the raster side evaluates.
enum Form {
    Spring(SpringDescription),
    Curve(CubicBezier, Duration),
}

impl Form {
    fn track(
        &self,
        start: TrackTime,
        from: TrackSample,
        to: f64,
    ) -> Result<MotionTrack, TrackError> {
        match self {
            Self::Spring(spring) => {
                let stiffness = spring.natural_frequency().powi(2);
                let spring =
                    Spring::try_with_damping_ratio(1.0, stiffness, spring.damping_ratio())?;
                SpringTrack::try_released(spring, start, from, to, TRACK_REST).map(Into::into)
            }
            Self::Curve(curve, length) => {
                CubicBezierTrack::try_continuing_from(*curve, start, *length, from, to)
                    .map(Into::into)
            }
        }
    }
}

/// `curve` as the raster side evaluates it, where it is one cubic Bézier.
fn bezier(curve: &SharedCurve) -> Option<CubicBezier> {
    let [(x1, y1), (x2, y2)] = curve.as_cubic()?.control_points();
    CubicBezier::try_new(x1, y1, x2, y2).ok()
}
