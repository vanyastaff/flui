//! The motion of a value that is sent from one end to the next as a whole, a mesh, a lens or a
//! decoration: a track of runs (ADR-0439 §2) where the raster side can draw it, run on the UI thread where it
//! cannot.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_animation::{
    Animatable, Animation, AnimationError, AnimationRegistry, AnimationRegistryUpdate, MotionSpec,
    MotionUpdate,
};
use flui_foundation::geometry::Lerp;
use flui_foundation::{ChangeNotifier, Subscription};
use flui_layer::{
    DecorationTrack, LensMix, LensTrack, MeshTrack, MotionTrack, TrackSample, TrackTime,
};
use flui_painting::styling::{BoxDecoration, MeshGradient};
use flui_scheduler::ClockSource;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::LifecycleContext;

use super::implicitly_animated::ImplicitMotion;
use super::property_motion::relay_to;
use super::tracked_motion::{clock_of, raster_track};

/// A track that is sent on from what it shows.
pub(crate) trait SentTrack: Clone + 'static {
    /// What the track moves.
    type Value: Clone + PartialEq + 'static;

    /// Whether a motion leads from one value to the other: where none does, the new one shows at once.
    fn meets(begin: &Self::Value, end: &Self::Value) -> bool;

    /// The value at `t` of the way between two that [meet](Self::meets).
    fn between(begin: &Self::Value, end: &Self::Value, t: f64) -> Self::Value;

    /// `under_way`, or a track at rest at `shown`, sent to `end`; `None` where no track states it.
    fn sent(
        under_way: Option<&Self>,
        shown: &Self::Value,
        end: &Self::Value,
        at: TrackTime,
        fade: MotionTrack,
    ) -> Option<Self>;

    /// The value at `at`.
    fn value_at(&self, at: TrackTime) -> Self::Value;
}

/// Any two decorations meet.
impl SentTrack for DecorationTrack {
    type Value = BoxDecoration;

    fn meets(_begin: &BoxDecoration, _end: &BoxDecoration) -> bool {
        true
    }

    fn between(begin: &BoxDecoration, end: &BoxDecoration, t: f64) -> BoxDecoration {
        BoxDecoration::lerp(begin, end, t)
    }

    fn sent(
        under_way: Option<&Self>,
        shown: &BoxDecoration,
        end: &BoxDecoration,
        at: TrackTime,
        fade: MotionTrack,
    ) -> Option<Self> {
        let under_way = under_way.map_or_else(|| Self::still(shown.clone()), Self::clone);
        under_way.try_sent(end.clone(), at, fade).ok()
    }

    fn value_at(&self, at: TrackTime) -> BoxDecoration {
        self.decoration_at(at)
    }
}

/// Meshes meet on the same grid.
impl SentTrack for MeshTrack {
    type Value = MeshGradient;

    fn meets(begin: &MeshGradient, end: &MeshGradient) -> bool {
        (begin.columns(), begin.rows()) == (end.columns(), end.rows())
    }

    fn between(begin: &MeshGradient, end: &MeshGradient, t: f64) -> MeshGradient {
        begin.lerp_to(end, t)
    }

    fn sent(
        under_way: Option<&Self>,
        shown: &MeshGradient,
        end: &MeshGradient,
        at: TrackTime,
        fade: MotionTrack,
    ) -> Option<Self> {
        let under_way = under_way.map_or_else(|| Self::still(shown.clone()), Self::clone);
        under_way.try_sent(end.clone(), at, fade).ok()
    }

    fn value_at(&self, at: TrackTime) -> MeshGradient {
        self.mesh_at(at)
    }
}

/// A lens meets any other, and no lens meets none.
impl SentTrack for LensTrack {
    type Value = Option<LensMix>;

    fn meets(begin: &Option<LensMix>, end: &Option<LensMix>) -> bool {
        begin.is_some() && end.is_some()
    }

    fn between(begin: &Option<LensMix>, end: &Option<LensMix>, t: f64) -> Option<LensMix> {
        Some(begin.as_ref()?.lerp_to(end.as_ref()?, t))
    }

    fn sent(
        under_way: Option<&Self>,
        shown: &Option<LensMix>,
        end: &Option<LensMix>,
        at: TrackTime,
        fade: MotionTrack,
    ) -> Option<Self> {
        let (shown, end) = ((*shown)?, (*end)?);
        let under_way = under_way.map_or_else(|| Self::still(shown), Self::clone);
        under_way.try_sent(end, at, fade).ok()
    }

    fn value_at(&self, at: TrackTime) -> Option<LensMix> {
        Some(self.mix_at(at))
    }
}

/// The two ends of a run.
struct Ends<T: SentTrack> {
    begin: T::Value,
    end: T::Value,
}

impl<T: SentTrack> Clone for Ends<T> {
    fn clone(&self) -> Self {
        Self {
            begin: self.begin.clone(),
            end: self.end.clone(),
        }
    }
}

impl<T: SentTrack> Animatable for Ends<T> {
    type Value = T::Value;

    fn transform(&self, t: f64) -> T::Value {
        if t == 0.0 {
            self.begin.clone()
        } else if t == 1.0 {
            self.end.clone()
        } else {
            T::between(&self.begin, &self.end, t)
        }
    }
}

/// The owner of one value that is sent from end to end.
///
/// A new end is stated as a track, with the animation held at that end, when the motion has a form the
/// raster side evaluates and the clock runs in real time
/// ([`AnimationRegistry::runs_in_real_time`]): each part of the value goes on from where it is, at
/// its speed, but a decoration sent to one of other parts is held as it stands
/// ([`DecorationTrack::try_sent`]). Otherwise the tree moves it from the value shown, at rest.
pub(crate) struct SentMotion<T: SentTrack> {
    /// The two ends of a run the tree moves; the same one twice where a track draws the motion.
    ends: Ends<T>,
    progress: ImplicitMotion<f64>,
    /// `ends` at `progress`.
    source: Rc<dyn Animation<T::Value>>,
    /// The run stated last, kept after it settles until the tree moves the value instead.
    track: Option<T>,
    /// Whether a track may lead from one value to another.
    may_track: fn(&T::Value, &T::Value) -> bool,
    clock: Option<ClockSource>,
    animation_registry: Option<AnimationRegistry>,
}

impl<T: SentTrack> fmt::Debug for SentMotion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SentMotion")
            .field("tracked", &self.track.is_some())
            .finish_non_exhaustive()
    }
}

impl<T: SentTrack> SentMotion<T> {
    /// At rest at `value`.
    pub(crate) fn new(
        label: &'static str,
        value: T::Value,
        motion: &MotionSpec,
        ctx: &dyn LifecycleContext,
    ) -> Self {
        Self::on(label, value, motion, clock_of(ctx))
    }

    /// At rest at `value`, its runs stated on `clock`.
    pub(crate) fn on(
        label: &'static str,
        value: T::Value,
        motion: &MotionSpec,
        clock: Option<ClockSource>,
    ) -> Self {
        let progress = ImplicitMotion::new(label, 1.0, 1.0, motion);
        let ends = Ends {
            begin: value.clone(),
            end: value,
        };
        Self {
            source: Rc::new(ends.clone().animate(Rc::new(progress.stream()))),
            ends,
            progress,
            track: None,
            may_track: |_, _| true,
            clock,
            animation_registry: None,
        }
    }

    /// The same with the tree moving the value between any two that `may_track` refuses: a change of
    /// the box's layout is no motion for the raster side.
    pub(crate) const fn tracked_where(
        mut self,
        may_track: fn(&T::Value, &T::Value) -> bool,
    ) -> Self {
        self.may_track = may_track;
        self
    }

    /// Tells `notifications` of each move the tree makes.
    pub(crate) fn relay_to(&self, notifications: &Rc<ChangeNotifier>) -> Subscription {
        relay_to(notifications, &self.progress.stream())
    }

    /// Follow the ambient clock: call from `init_state` and `did_change_dependencies`.
    pub(crate) fn bind(&mut self, ctx: &dyn LifecycleContext) {
        self.bind_to(AnimationRegistryScope::maybe_of(ctx));
    }

    /// Follow `animation_registry`.
    pub(crate) fn bind_to(&mut self, animation_registry: Option<AnimationRegistry>) {
        self.animation_registry = animation_registry;
        self.progress.bind_to(self.animation_registry.as_ref());
    }

    /// The value the tree shows, held at the end of the motion while a track draws it.
    pub(crate) fn source(&self) -> Rc<dyn Animation<T::Value>> {
        Rc::clone(&self.source)
    }

    /// The value a run of the tree starts from, for a render object not mounted yet.
    pub(crate) fn begin(&self) -> &T::Value {
        &self.ends.begin
    }

    /// The track that draws the value in place of [`Self::source`].
    pub(crate) fn track(&self) -> Option<T> {
        self.track.clone()
    }

    fn now(&self) -> TrackTime {
        (self.clock.as_ref()).map_or(TrackTime::REST, |clock| TrackTime::now(clock))
    }

    /// The value shown at `now`.
    fn shown(&self, now: TrackTime) -> T::Value {
        match &self.track {
            Some(track) => track.value_at(now),
            None => self.ends.transform(self.progress.value()),
        }
    }

    /// The motion to `end` from `shown` at `now` as a track; `None` where the tree is to move it.
    fn lay(
        &self,
        shown: &T::Value,
        end: &T::Value,
        motion: &MotionSpec,
        now: TrackTime,
    ) -> Option<T> {
        if self.clock.is_none()
            || !self
                .animation_registry
                .as_ref()
                .is_some_and(AnimationRegistry::runs_in_real_time)
        {
            return None;
        }
        let whole = TrackSample {
            value: 1.0,
            velocity: 0.0,
        };
        let fade = raster_track(motion, now, whole, 0.0)?;
        T::sent(self.track.as_ref(), shown, end, now, fade)
    }

    /// Move toward `end` by `motion`; the same end leaves a stated track alone.
    pub(crate) fn retarget(&mut self, end: T::Value, motion: &MotionSpec) {
        let label = self.progress.label();
        let staged = Cell::new(None);
        // Dropped once the run is under way: what it held is the application's.
        let mut replaced = None;
        let result = MotionUpdate::run_with(
            |update| {
                staged.set(self.stage(update, end, motion)?);
                Ok(())
            },
            || replaced = staged.take().map(StagedSend::commit),
        );
        if let Err(error) = result {
            tracing::warn!(%error, label, "implicit motion refused; retaining the published run");
        }
        drop(replaced);
    }

    /// Stages [`retarget`](Self::retarget) in an `update` of several values, whose `admitted` is to
    /// [commit](StagedSend::commit) what this answers: `None` where the motion goes on as it was.
    pub(crate) fn stage<'owners>(
        &'owners mut self,
        update: &mut MotionUpdate<'owners>,
        end: T::Value,
        motion: &MotionSpec,
    ) -> Result<Option<StagedSend<'owners, T>>, AnimationError> {
        if end == self.ends.end {
            // A motion change alone applies to a run the tree moves.
            if self.track.is_none() {
                update.retarget(self.progress.owner_mut(), 1.0, motion.clone())?;
            }
            return Ok(None);
        }
        let now = self.now();
        let shown = self.shown(now);
        let meets = T::meets(&shown, &end);
        let track = if meets && (self.may_track)(&shown, &end) {
            self.lay(&shown, &end, motion, now)
        } else {
            None
        };
        let moves = meets && track.is_none();
        let begin = if moves { shown } else { end.clone() };
        let ends = Ends { begin, end };
        let source = Rc::new(ends.clone().animate(Rc::new(self.progress.stream())));
        let origin = if moves { 0.0 } else { 1.0 };
        update.restart(self.progress.owner_mut(), origin, 1.0, motion.clone())?;
        Ok(Some(StagedSend {
            ends: (&mut self.ends, ends),
            source: (&mut self.source, source),
            track: (&mut self.track, track),
        }))
    }

    /// Stages [`bind_to`](Self::bind_to) in an `update` of several values.
    pub(crate) fn stage_binding<'owners>(
        &'owners mut self,
        update: &mut AnimationRegistryUpdate<'owners>,
        animation_registry: Option<AnimationRegistry>,
    ) {
        update.rebind(self.progress.owner_mut(), animation_registry.as_ref());
        self.animation_registry = animation_registry;
    }

    /// Stages [`dispose`](Self::dispose) in an `update` of several values.
    pub(crate) fn stage_disposal<'owners>(&'owners mut self, update: &mut MotionUpdate<'owners>) {
        update.dispose(self.progress.owner_mut());
    }

    pub(crate) fn dispose(&mut self) {
        self.progress.dispose();
    }
}

/// A run whose motion is staged, to take its place once that is admitted.
pub(crate) struct StagedSend<'owners, T: SentTrack> {
    ends: Replacing<'owners, Ends<T>>,
    source: Replacing<'owners, Rc<dyn Animation<T::Value>>>,
    track: Replacing<'owners, Option<T>>,
}

/// A place and what it is to hold.
type Replacing<'owners, V> = (&'owners mut V, V);

impl<T: SentTrack> StagedSend<'_, T> {
    /// Puts the run in its place and answers the source it replaces, to be dropped once the update is
    /// over.
    pub(crate) fn commit(self) -> Rc<dyn Animation<T::Value>> {
        *self.ends.0 = self.ends.1;
        *self.track.0 = self.track.1;
        std::mem::replace(self.source.0, self.source.1)
    }
}
