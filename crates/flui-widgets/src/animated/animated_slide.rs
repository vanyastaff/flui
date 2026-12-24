//! [`AnimatedSlide`] — translates its child by a fraction of its own size,
//! animating to each new offset while keeping the velocity it had.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation, SpringDescription};
use flui_foundation::CreationSite;
use flui_layer::{Spring, SpringTrack, TrackSample, TrackTime, TransformTrack};
use flui_scheduler::ClockSource;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use flui_objects::TranslationFraction;

use crate::SlideTransition;
use crate::animated::implicitly_animated::{ImplicitMotion, MotionBuilder};

/// Translates its child by `offset`, a fraction of the child's own size,
/// animating to each new offset it is given.
///
/// The first build shows the child at `offset` with no motion; a later build
/// with a different offset moves from the offset currently shown. The slide
/// is paint-only and hit-testing follows it. A non-finite first offset is
/// shown as zero; a later non-finite offset is refused and the current
/// motion continues.
///
/// With a [`spring`](MotionBuilder::spring) motion in a tree bound to a UI
/// runtime, the move is stated once as a motion track (ADR-0439 §2): the
/// raster side draws it at each of its ticks with no frame from this tree,
/// a pointer event hits the child where the track places it at the event's
/// time, and coordinate queries and semantics read the new offset. A curve
/// runs frame by frame on the UI thread.
///
/// ```
/// use flui_objects::TranslationFraction;
/// use flui_widgets::{AnimatedSlide, MotionBuilder, SizedBox};
/// use std::time::Duration;
///
/// let hidden = AnimatedSlide::new(TranslationFraction::new(0.0, 1.0)).child(SizedBox::new(40.0, 40.0))
///     .duration(Duration::from_millis(250));
/// # let _ = hidden;
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedSlide {
    offset: TranslationFraction,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedSlide {
    /// Translate by `offset` with the default motion, with no child yet.
    #[track_caller]
    pub fn new(offset: TranslationFraction) -> Self {
        Self {
            offset,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedSlide {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedSlide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedSlide")
            .field("offset", &self.offset)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// How close to rest, in fractions of the child's size, a track is stated to come: the
/// render object draws it at rest within half a device pixel of its own size instead.
const TRACK_REST_FRACTION: f64 = 1e-4;

/// Owns the slide motion and the stable stream the transition observes.
///
/// Under a [`MotionSpec::Spring`] in a tree bound to a UI runtime, a new offset is not
/// animated here: the animation holds the target and `track` states the whole spring from
/// the offset shown to it, which the raster side draws and the hit test reads at the time
/// it asks about (ADR-0439 §2). Any other motion runs on the animation.
#[derive(Debug)]
pub struct AnimatedSlideState {
    animation: ImplicitMotion<TranslationFraction>,
    proxy: ProxyAnimation<TranslationFraction>,
    /// The UI runtime's clock, whose epoch the track's times count from; `None` in a tree
    /// bound to no runtime, where every motion runs on the animation.
    clock: Option<ClockSource>,
    /// The spring from the offset shown to the animation's target, as an offset from that
    /// target in fractions of the child's size; kept after it settles, at rest at zero.
    track: Option<TransformTrack>,
    child: Child,
}

impl AnimatedSlideState {
    /// The offset shown at `now` and its velocity per second: the animation's, plus the
    /// track's offset over it.
    fn shown(&self, now: TrackTime) -> (TranslationFraction, [f64; 2]) {
        let value = self.animation.value();
        let velocity = self.animation.velocity();
        match &self.track {
            Some(track) => {
                let offset = track.offset_at(now);
                let rate = track.velocity_at(now);
                (
                    TranslationFraction::new(value.dx + offset.dx, value.dy + offset.dy),
                    [velocity[0] + rate.dx, velocity[1] + rate.dy],
                )
            }
            None => (value, velocity),
        }
    }

    /// Moves to `target` by `spring` on the raster side: the animation holds `target` and
    /// the track goes from the offset shown at `now`, its velocity kept, to zero over it.
    /// Returns whether the track was stated; a refused one leaves the motion as it was.
    fn track_to(
        &mut self,
        target: TranslationFraction,
        spring: SpringDescription,
        now: TrackTime,
    ) -> bool {
        let (shown, velocity) = self.shown(now);
        let axis = |from: f64, velocity: f64, to: f64| {
            let spring = Spring::try_with_damping_ratio(
                1.0,
                spring.natural_frequency().powi(2),
                spring.damping_ratio(),
            )?;
            SpringTrack::try_released(
                spring,
                now,
                TrackSample {
                    value: from - to,
                    velocity,
                },
                0.0,
                TRACK_REST_FRACTION,
            )
        };
        let track = axis(shown.dx, velocity[0], target.dx).and_then(|x| {
            let y = axis(shown.dy, velocity[1], target.dy)?;
            Ok(TransformTrack::translation(x.into(), y.into()))
        });
        match track {
            Ok(track) => {
                if !self.animation.snap(target) {
                    return false;
                }
                self.track = Some(track);
                true
            }
            Err(error) => {
                tracing::warn!(%error, "AnimatedSlide: a spring the raster side cannot draw");
                false
            }
        }
    }

    /// Moves to `target` by `motion` on the animation, from the offset shown when a track
    /// was moving it.
    fn animate_to(&mut self, target: TranslationFraction, motion: &MotionSpec) {
        match (self.track.take(), &self.clock) {
            (Some(track), Some(clock)) => {
                let now = TrackTime::now(clock);
                let offset = track.offset_at(now);
                let value = self.animation.value();
                let origin = TranslationFraction::new(value.dx + offset.dx, value.dy + offset.dy);
                self.animation.restart_then(origin, target, motion, || {});
            }
            _ => {
                self.animation.retarget(target, motion);
            }
        }
    }
}

impl StatefulView for AnimatedSlide {
    type State = AnimatedSlideState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let animation = ImplicitMotion::new(
            "AnimatedSlide",
            self.offset,
            TranslationFraction::ZERO,
            &self.motion,
        );
        let proxy = ProxyAnimation::new(Rc::new(animation.stream()));
        AnimatedSlideState {
            animation,
            proxy,
            clock: ctx.timer().map(|timer| timer.clock().clone()),
            track: None,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedSlide> for AnimatedSlideState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.animation.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.animation.bind(ctx);
    }

    fn build(&self, _view: &AnimatedSlide, _ctx: &dyn BuildContext) -> impl IntoView {
        SlideTransition::new(Rc::new(self.proxy.clone()))
            .track(self.track)
            .child_slot(self.child.clone())
    }

    fn did_update_view(&mut self, _old_view: &AnimatedSlide, new_view: &AnimatedSlide) {
        self.child = new_view.child.clone();
        let target = new_view.offset;
        if self.track.is_some() && *self.animation.target() == target {
            // The track already moves to this offset; a rebuild leaves it running.
            return;
        }
        let tracked = match (&new_view.motion, &self.clock) {
            (MotionSpec::Spring(spring), Some(clock)) if *self.animation.target() != target => {
                let now = TrackTime::now(clock);
                self.track_to(target, *spring, now)
            }
            _ => false,
        };
        if !tracked {
            self.animate_to(target, &new_view.motion);
        }
    }

    fn dispose(&mut self) {
        self.animation.dispose();
    }
}
