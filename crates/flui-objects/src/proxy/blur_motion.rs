//! The strength of a blur that an animation or a motion track states, for the render objects
//! that blur by it.

use flui_animation::ProxyAnimation;
use flui_layer::{BlurTrack, LayerFilter, MotionTrack, TrackTime};
use flui_painting::paint::{FilterLength, ImageFilter, TileMode};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use super::sampled_motion::SampledMotion;

/// The standard deviation of a blur, and how the blur reads past the edges of its input.
#[derive(Debug)]
pub(super) struct BlurMotion {
    sigma: SampledMotion<MotionTrack>,
    /// The blur of the track `sigma` was stated last.
    blur: Option<BlurTrack>,
    edges: TileMode,
}

impl BlurMotion {
    /// Follows `sigma`, one that is not finite at the start zero, and reads past the edges of its
    /// input as `edges` says.
    pub(super) fn new(sigma: ProxyAnimation<f64>, edges: TileMode) -> Self {
        Self {
            sigma: SampledMotion::new(sigma),
            blur: None,
            edges,
        }
    }

    /// The deviation the animation states, where a drawn track rests.
    pub(super) fn sigma(&self) -> f64 {
        self.sigma.value()
    }

    /// Whether it blurs nothing: all along the drawn track, or at the animation's value.
    pub(super) fn is_clear(&self) -> bool {
        self.sigma.drawn_track().is_none() && self.sigma() <= 0.0
    }

    /// As [`SampledMotion::set_track`].
    pub(super) fn set_track(&mut self, track: Option<MotionTrack>) -> bool {
        let changed = self.sigma.set_track(track);
        let drawn = self.sigma.drawn_track();
        if self.blur.as_ref().map(BlurTrack::sigma) != drawn {
            self.blur = drawn.map(|&sigma| BlurTrack::with_tile_mode(sigma, self.edges));
        }
        changed
    }

    pub(super) fn drawn_track(&self) -> Option<&BlurTrack> {
        (self.blur.as_ref()).filter(|_| self.sigma.drawn_track().is_some())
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
        let sigma = FilterLength::try_new(self.sigma()).unwrap_or(FilterLength::ZERO);
        ImageFilter::blur_with_tile_mode(sigma, sigma, self.edges)
    }

    /// As [`SampledMotion::settle`].
    pub(super) fn settle(&mut self, at: TrackTime) -> bool {
        self.sigma.settle(at)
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
