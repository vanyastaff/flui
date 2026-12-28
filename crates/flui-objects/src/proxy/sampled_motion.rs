//! A value that an animation or a motion track states, for the render objects that draw by it.

use flui_animation::ProxyAnimation;
use flui_layer::{ClipMotion, MotionTrack, TrackTime};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use super::inset_clip::InsetClip;
use crate::animation_sample::AnimationSample;

/// The whole motion of a value as the raster side draws it.
pub(super) trait DrawnMotion: Clone + PartialEq {
    /// What an animation states of it at each of its frames.
    type Value: Clone + PartialEq + std::fmt::Debug + 'static;

    /// What is drawn before the first value that is taken.
    const FALLBACK: Self::Value;

    /// Whether the value can be drawn; one that cannot is not taken.
    fn admits(value: &Self::Value) -> bool;

    /// Whether any moment of it differs from what the value at its rest shows.
    fn is_seen(&self) -> bool;

    fn settles_at(&self) -> TrackTime;

    /// Whether its rest shows what `value` does.
    fn rests_as(&self, value: &Self::Value) -> bool;
}

/// A length that is drawn from zero up.
impl DrawnMotion for MotionTrack {
    type Value = f64;
    const FALLBACK: f64 = 0.0;

    fn admits(value: &f64) -> bool {
        value.is_finite()
    }

    fn is_seen(&self) -> bool {
        self.extent().1 > 0.0
    }

    fn settles_at(&self) -> TrackTime {
        Self::settles_at(self)
    }

    fn rests_as(&self, value: &f64) -> bool {
        self.rest().max(0.0) == value.max(0.0)
    }
}

impl DrawnMotion for ClipMotion {
    type Value = InsetClip;
    const FALLBACK: InsetClip = InsetClip::ZERO;

    fn admits(value: &InsetClip) -> bool {
        value.is_finite()
    }

    fn is_seen(&self) -> bool {
        true
    }

    fn settles_at(&self) -> TrackTime {
        Self::settles_at(self)
    }

    fn rests_as(&self, value: &InsetClip) -> bool {
        let (insets, radii) = self.at(TrackTime::REST);
        InsetClip { insets, radii }.drawn() == value.drawn()
    }
}

/// The value of an animation, or a track in its place until the raster side reports it settled
/// (ADR-0439 §2).
#[derive(Debug)]
pub(super) struct SampledMotion<M: DrawnMotion> {
    value: AnimationSample<M::Value>,
    /// The motion as [`set_track`](Self::set_track) stated it, kept after it settles, so the same
    /// track stated again changes nothing.
    track: Option<M>,
    /// Whether the node draws `track`: until the raster side reported it settled.
    drawn: bool,
}

impl<M: DrawnMotion> SampledMotion<M> {
    /// Follows `value`, from [`DrawnMotion::FALLBACK`] where the first one is not taken.
    pub(super) fn new(value: ProxyAnimation<M::Value>) -> Self {
        Self {
            value: AnimationSample::new(value, M::FALLBACK, M::admits),
            track: None,
            drawn: false,
        }
    }

    /// The value the animation states, where a drawn track rests.
    pub(super) fn value(&self) -> M::Value {
        self.value.get()
    }

    /// States the whole motion, or takes it back with `None`; whether that changes what is drawn. A
    /// motion that is never seen is not drawn: the animation's value shows the same.
    pub(super) fn set_track(&mut self, track: Option<M>) -> bool {
        if self.track == track {
            return false;
        }
        let shown = self.drawn;
        self.drawn = track.as_ref().is_some_and(M::is_seen);
        self.track = track;
        shown || self.drawn
    }

    pub(super) fn drawn_track(&self) -> Option<&M> {
        self.track.as_ref().filter(|_| self.drawn)
    }

    /// Whether the raster side's report of `at` puts the animation's value in the place of the
    /// track. The animation holds the value the track rests at; a track that rests elsewhere
    /// stays drawn, or dropping it would change the picture.
    pub(super) fn settle(&mut self, at: TrackTime) -> bool {
        let rests = (self.drawn_track()).is_some_and(|track| {
            at >= track.settles_at() && self.value.with(|v| track.rests_as(v))
        });
        self.drawn &= !rests;
        rests
    }

    /// Marks the node with `impact` at each new value of the animation.
    pub(super) fn attach(
        &mut self,
        handle: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) {
        self.value.attach(handle, impact);
    }

    pub(super) fn detach(&mut self) {
        self.value.detach();
    }
}
