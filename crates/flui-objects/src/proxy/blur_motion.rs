//! The strength of a blur that an animation or a motion track states, for the render objects
//! that blur by it.

use flui_layer::{BlurTrack, LayerFilter, MotionTrack};
use flui_painting::paint::{FilterLength, ImageFilter, TileMode};
use flui_rendering::layout::Tracked;

/// The standard deviation of a blur: the value of an animation, or a track in its place until
/// the raster side reports it settled (ADR-0439 §2).
pub(super) type Sigma = Tracked<f64, BlurTrack>;

/// `track` for a [`Sigma`] of a blur that reads past the edges of its input
/// as `edges` says. A motion that never blurs is not drawn: the animation's value shows the same.
pub(super) fn track(track: Option<MotionTrack>, edges: TileMode) -> Option<BlurTrack> {
    track
        .filter(|track| track.extent().1 > 0.0)
        .map(|sigma| BlurTrack::with_tile_mode(sigma, edges))
}

/// Whether it blurs nothing: all along the drawn track, or at the animation's value.
pub(super) fn is_clear(sigma: &Sigma) -> bool {
    sigma.track().is_none() && *sigma.value() <= 0.0
}

/// What a layer blurred by `sigma` filters by.
pub(super) fn filter(sigma: &Sigma, edges: TileMode) -> LayerFilter {
    if let Some(track) = sigma.track() {
        return track.clone().into();
    }
    // The value is finite, and one below zero is no length: it blurs nothing.
    let length = FilterLength::try_new(*sigma.value()).unwrap_or(FilterLength::ZERO);
    ImageFilter::blur_with_tile_mode(length, length, edges).into()
}
