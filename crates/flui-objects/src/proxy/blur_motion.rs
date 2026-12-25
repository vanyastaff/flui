//! The strength of a blur that an animation or a motion track states, for the render objects
//! that blur by it.

use flui_animation::ProxyAnimation;
use flui_layer::{BlurTrack, LayerFilter, MotionTrack, TrackTime};
use flui_painting::paint::{FilterLength, ImageFilter, TileMode};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use crate::animation_sample::AnimationSample;

/// The standard deviation of a blur: the value of an animation, or a track in its place until
/// the raster side reports it settled (ADR-0439 §2).
#[derive(Debug)]
pub(super) struct BlurMotion {
    sigma: AnimationSample<f64>,
    /// The motion as [`set_track`](Self::set_track) stated it, kept after it settles, so the same
    /// track stated again changes nothing.
    track: Option<BlurTrack>,
    /// Whether the node draws `track`: until the raster side reported it settled.
    drawn: bool,
    /// How the blur reads past the edges of its input.
    edges: TileMode,
}

impl BlurMotion {
    /// Follows `sigma`, one that is not finite at the start zero, and reads past the edges of its
    /// input as `edges` says.
    pub(super) fn new(sigma: ProxyAnimation<f64>, edges: TileMode) -> Self {
        Self {
            sigma: AnimationSample::new(sigma, 0.0, |sigma| sigma.is_finite()),
            track: None,
            drawn: false,
            edges,
        }
    }

    /// The deviation the animation states, where a drawn track rests.
    pub(super) fn sigma(&self) -> f64 {
        self.sigma.get()
    }

    /// Whether it blurs nothing: all along the drawn track, or at the animation's value.
    pub(super) fn is_clear(&self) -> bool {
        let widest = self.drawn_track().map(|track| track.sigma().extent().1);
        widest.unwrap_or_else(|| self.sigma()) <= 0.0
    }

    /// States the whole motion, or takes it back with `None`; whether that changes what is drawn. A
    /// motion that never blurs is not drawn: the animation's value shows the same.
    pub(super) fn set_track(&mut self, track: Option<MotionTrack>) -> bool {
        if self.track.as_ref().map(BlurTrack::sigma) == track.as_ref() {
            return false;
        }
        let shown = self.drawn;
        self.drawn = track.is_some_and(|track| track.extent().1 > 0.0);
        self.track = track.map(|sigma| BlurTrack::with_tile_mode(sigma, self.edges));
        shown || self.drawn
    }

    pub(super) fn drawn_track(&self) -> Option<&BlurTrack> {
        self.track.as_ref().filter(|_| self.drawn)
    }

    /// What the node's layer filters by.
    pub(super) fn filter(&self) -> LayerFilter {
        match self.drawn_track() {
            Some(track) => track.clone().into(),
            None => self.still().into(),
        }
    }

    /// The blur the animation states.
    fn still(&self) -> ImageFilter {
        // The sample is finite, and one below zero is no length: it blurs nothing.
        let sigma = FilterLength::try_new(self.sigma.get()).unwrap_or(FilterLength::ZERO);
        ImageFilter::blur_with_tile_mode(sigma, sigma, self.edges)
    }

    /// Whether the raster side's report of `at` puts the animation's value in the place of the
    /// track. The animation holds the value the track rests at; a track that rests elsewhere
    /// stays drawn, or dropping it would change the picture.
    pub(super) fn settle(&mut self, at: TrackTime) -> bool {
        let rests = self.drawn_track().is_some_and(|track| {
            track.sigma().is_settled(at) && track.filter_at(TrackTime::REST) == self.still()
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
        self.sigma.attach(handle, impact);
    }

    pub(super) fn detach(&mut self) {
        self.sigma.detach();
    }
}
