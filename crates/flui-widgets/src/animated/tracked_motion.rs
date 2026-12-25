//! The motion of an implicit widget whose value the raster side can draw by itself: stated once
//! as a motion track (ADR-0439 §2) where it can be, run on the UI thread where it cannot.

use std::time::Duration;

use flui_animation::__runtime::Reversal;
use flui_animation::{
    AnimatedValueView, AnimationVector, Curve, MotionSpec, MotionValue, SharedCurve,
    SpringDescription, Vsync,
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
/// `RenderAnimatedTransform`.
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

impl<V: Copy + PartialEq> TrackedRun<V> {
    fn settles_at(&self) -> TrackTime {
        match &self.track {
            ValueTrack::Scalar(track) => track.settles_at(),
            ValueTrack::Pair(first, second) => first.settles_at().max(second.settles_at()),
        }
    }
}

/// The value a widget shows and its rate of change per second.
struct Shown<V> {
    value: V,
    velocity: V,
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
        T::from_vector(self.shown(self.now()).value)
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
    /// the same motion leaves the run alone; under another curve of the same duration it keeps
    /// the time of arrival, as an [`AnimatedValue`](flui_animation::AnimatedValue) does.
    pub(crate) fn retarget(&mut self, target: T, motion: &MotionSpec) -> bool {
        let now = self.now();
        let same = self.animation.target().to_vector() == target.to_vector();
        match &self.run {
            Some(run) if same && (run.motion == *motion || now >= run.settles_at()) => return true,
            None if same => return self.animation.retarget(target, motion),
            _ => {}
        }
        if let Some(run) = self.lay(&target, same, motion, now) {
            if !self.animation.snap(target) {
                return false;
            }
            self.run = Some(run);
            return true;
        }
        if self.run.is_none() {
            return self.animation.retarget(target, motion);
        }
        let origin = T::from_vector(self.shown(now).value);
        let admitted = self.animation.restart_then(origin, target, motion, || {});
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

    fn shown(&self, now: TrackTime) -> Shown<T::Vector> {
        let mut shown = Shown {
            value: self.animation.value().to_vector(),
            velocity: self.animation.velocity(),
        };
        let mut read = |component: usize, track: &MotionTrack| {
            let sample = track.evaluate(now);
            shown.value.as_mut()[component] = sample.value;
            shown.velocity.as_mut()[component] = sample.velocity;
        };
        match self.run.as_ref().map(|run| &run.track) {
            Some(ValueTrack::Scalar(track)) => read(0, track),
            Some(ValueTrack::Pair(first, second)) => {
                read(0, first);
                read(1, second);
            }
            None => {}
        }
        shown
    }

    /// The run to `target` as a track from what is shown at `now`; `None` where the animation
    /// is to run it, or refuse it.
    fn lay(
        &self,
        target: &T,
        same: bool,
        motion: &MotionSpec,
        now: TrackTime,
    ) -> Option<TrackedRun<T::Vector>> {
        self.clock.as_ref()?;
        if !self.vsync.as_ref()?.runs_in_real_time() {
            return None;
        }
        let shown = self.shown(now);
        let goal = target.to_vector();
        let mut reversal = Reversal::from_start(shown.value);
        let form = match motion {
            MotionSpec::Spring(spring) => Form::Spring(*spring),
            MotionSpec::Curve { duration, curve } => {
                let running = self.run.as_ref().filter(|run| now < run.settles_at());
                if !same && let Some(run) = running {
                    reversal = run.reversal.interrupt(shown.value, goal, motion, || {
                        Some((self.animation.target().to_vector(), run.eased(now)?))
                    });
                }
                let left = running.filter(|run| {
                    same && matches!(&run.motion, MotionSpec::Curve { duration: old, .. } if old == duration)
                });
                let length = match left {
                    Some(run) => run.settles_at().saturating_duration_since(now),
                    None => reversal.run_length(*duration)?,
                };
                Form::Curve(bezier(curve)?, length)
            }
            _ => return None,
        };
        let track = |component: usize| {
            let from = TrackSample {
                value: shown.value.as_ref()[component],
                velocity: shown.velocity.as_ref()[component],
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
                reversal,
            }),
            Err(error) => {
                tracing::debug!(%error, "a motion the raster side cannot draw runs as an animation");
                None
            }
        }
    }
}

impl<V: Copy + PartialEq> TrackedRun<V> {
    /// The eased fraction of a curve run travelled by `now`.
    fn eased(&self, now: TrackTime) -> Option<f64> {
        let MotionSpec::Curve { curve, .. } = &self.motion else {
            return None;
        };
        let whole = self.settles_at().saturating_duration_since(self.start);
        let travelled = now.saturating_duration_since(self.start);
        Some(curve.transform(travelled.div_duration_f64(whole).clamp(0.0, 1.0)))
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
