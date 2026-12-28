//! One number that an animation or a motion track states, for the render objects that draw by it.

use flui_animation::ProxyAnimation;
use flui_layer::{MotionTrack, TrackTime};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use crate::animation_sample::AnimationSample;

/// A length that is drawn from zero up: the value of an animation, or a track in its place until
/// the raster side reports it settled (ADR-0439 §2).
#[derive(Debug)]
pub(super) struct ScalarMotion {
    value: AnimationSample<f64>,
    /// The motion as [`set_track`](Self::set_track) stated it, kept after it settles, so the same
    /// track stated again changes nothing.
    track: Option<MotionTrack>,
    /// Whether the node draws `track`: until the raster side reported it settled.
    drawn: bool,
}

impl ScalarMotion {
    /// Follows `value`; one that is not finite at the start is zero, and later ones are not taken.
    pub(super) fn new(value: ProxyAnimation<f64>) -> Self {
        Self {
            value: AnimationSample::new(value, 0.0, |value| value.is_finite()),
            track: None,
            drawn: false,
        }
    }

    /// The value the animation states, where a drawn track rests.
    pub(super) fn value(&self) -> f64 {
        self.value.get()
    }

    /// States the whole motion, or takes it back with `None`; whether that changes what is drawn. A
    /// motion that never rises above zero is not drawn: the animation's value shows the same.
    pub(super) fn set_track(&mut self, track: Option<MotionTrack>) -> bool {
        if self.track == track {
            return false;
        }
        let shown = self.drawn;
        self.drawn = track.is_some_and(|track| track.extent().1 > 0.0);
        self.track = track;
        shown || self.drawn
    }

    pub(super) fn drawn_track(&self) -> Option<&MotionTrack> {
        self.track.as_ref().filter(|_| self.drawn)
    }

    /// Whether the raster side's report of `at` puts the animation's value in the place of the
    /// track. The animation holds the value the track rests at; a track that rests elsewhere
    /// stays drawn, or dropping it would change the picture.
    pub(super) fn settle(&mut self, at: TrackTime) -> bool {
        let rests = self.drawn_track().is_some_and(|track| {
            track.is_settled(at) && track.rest().max(0.0) == self.value().max(0.0)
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
