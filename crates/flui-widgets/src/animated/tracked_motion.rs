//! The motion of an implicit widget whose value the raster side can draw by itself: stated once
//! as a motion track (ADR-0439 §2) where it can be, run on the UI thread where it cannot.

use std::time::Duration;

use flui_animation::__runtime::{Reversal, Turn, Underway};
use flui_animation::{
    AnimatedValueView, AnimationVector, MotionSpec, MotionValue, SharedCurve, SpringDescription,
    Vsync,
};
use flui_layer::{
    CubicBezier, CubicBezierTrack, MotionTrack, Spring, SpringTrack, TrackError, TrackSample,
    TrackTime,
};
use flui_objects::ValueTrack;
use flui_scheduler::ClockSource;
use flui_view::environment::VsyncScope;
use flui_view::prelude::LifecycleContext;

use super::implicitly_animated::ImplicitMotion;

/// How close to rest, in units of the value, a spring is stated to come: the render object
/// draws it at rest within half a device pixel of its own size instead.
const TRACK_REST: f64 = 1e-4;

/// The owner of one implicitly animated value of one or two components, for a widget over
/// `RenderAnimatedTransform`, `RenderAnimatedOpacity`, `RenderAnimatedBlur`,
/// `RenderAnimatedBackdropBlur` or `RenderAnimatedClip`.
///
/// A new target is stated as a track, with the animation held at that target, when its motion
/// has a closed form the raster side evaluates (a spring, a [`Cubic`](flui_animation::Cubic)
/// curve, [`Linear`](flui_animation::Linear)) and a run started now would move with the frame
/// clock ([`Vsync::runs_in_real_time`]). Otherwise the animation runs, by the same formulas:
/// reduced motion lands at once, a paused or slowed clock moves the value as it moves, and a
/// muted subtree draws nothing new.
#[derive(Debug)]
pub(crate) struct TrackedMotion<T: MotionValue + 'static> {
    animation: ImplicitMotion<T>,
    /// The UI runtime's clock, whose epoch a track's times count from; `None` in a tree bound
    /// to no runtime.
    clock: Option<ClockSource>,
    vsync: Option<Vsync>,
    /// The run stated last, kept after it settles until the animation runs instead.
    run: Option<TrackedRun<T::Vector>>,
}

/// A run stated as a track.
#[derive(Debug)]
struct TrackedRun<V> {
    track: ValueTrack,
    motion: MotionSpec,
    start: TrackTime,
    reversal: Reversal<V>,
}

impl<V: AnimationVector> TrackedRun<V> {
    fn settles_at(&self) -> TrackTime {
        match &self.track {
            ValueTrack::Scalar(track) => track.settles_at(),
            ValueTrack::Pair(first, second) => first.settles_at().max(second.settles_at()),
        }
    }

    /// The run as it stands at `now`.
    fn underway(&self, now: TrackTime) -> Underway<'_, V> {
        let (mut value, mut velocity, mut target) = (V::ZERO, V::ZERO, V::ZERO);
        let mut read = |component: usize, track: &MotionTrack| {
            let sample = track.evaluate(now);
            value.as_mut()[component] = sample.value;
            velocity.as_mut()[component] = sample.velocity;
            target.as_mut()[component] = track.rest();
        };
        match &self.track {
            ValueTrack::Scalar(track) => read(0, track),
            ValueTrack::Pair(first, second) => {
                read(0, first);
                read(1, second);
            }
        }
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

impl<T: MotionValue + 'static> TrackedMotion<T> {
    /// At rest at `initial`, as [`ImplicitMotion::new`].
    pub(crate) fn new(
        label: &'static str,
        initial: T,
        fallback: T,
        motion: &MotionSpec,
        ctx: &dyn LifecycleContext,
    ) -> Self {
        Self {
            animation: ImplicitMotion::new(label, initial, fallback, motion),
            clock: ctx.timer().map(|timer| timer.clock().clone()),
            vsync: None,
            run: None,
        }
    }

    /// Follow the ambient clock: call from `init_state` and `did_change_dependencies`.
    pub(crate) fn bind(&mut self, ctx: &dyn LifecycleContext) {
        self.animation.bind(ctx);
        self.vsync = VsyncScope::maybe_of(ctx);
    }

    /// The value shown now.
    pub(crate) fn value(&self) -> T {
        T::from_vector(self.underway(self.now()).value)
    }

    /// The value the motion goes to.
    pub(crate) fn target(&self) -> &T {
        self.animation.target()
    }

    /// The track that draws the value in place of [`stream`](Self::stream), for the render
    /// object.
    pub(crate) fn track(&self) -> Option<ValueTrack> {
        self.run.as_ref().map(|run| run.track)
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
        let now = self.now();
        let goal = target.to_vector();
        let Some(turn) = self.underway(now).turn(goal, motion) else {
            return self.run.is_some() || self.animation.retarget(target, motion);
        };
        if let Some(run) = self.lay(turn, goal, motion, now) {
            if !self.animation.snap(target) {
                return false;
            }
            self.run = Some(run);
            return true;
        }
        if self.run.is_none() {
            return self.animation.retarget(target, motion);
        }
        let admitted = self.animation.take_turn(turn, target, motion);
        if admitted {
            self.run = None;
        }
        admitted
    }

    pub(crate) fn dispose(&mut self) {
        self.animation.dispose();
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

    /// Whether a run may be stated as a track now ([`Vsync::runs_in_real_time`]).
    fn runs_in_real_time(&self) -> bool {
        self.clock.is_some() && self.vsync.as_ref().is_some_and(Vsync::runs_in_real_time)
    }

    /// The run from `turn` to `goal` as a track that starts at `now`; `None` where the
    /// animation is to run it, or refuse it.
    fn lay(
        &self,
        turn: Turn<T::Vector>,
        goal: T::Vector,
        motion: &MotionSpec,
        now: TrackTime,
    ) -> Option<TrackedRun<T::Vector>> {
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
        let track = |component: usize| {
            let from = TrackSample {
                value: turn.value.as_ref()[component],
                velocity: turn.velocity.as_ref()[component],
            };
            form.track(now, from, goal.as_ref()[component])
        };
        let track = match T::Vector::COMPONENTS {
            1 => track(0).map(ValueTrack::Scalar),
            2 => track(0).and_then(|first| Ok(ValueTrack::Pair(first, track(1)?))),
            _ => return None,
        };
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
