//! What a filter layer filters by: one filter, or a blur that moves.

use std::borrow::Cow;
use std::sync::Arc;

use flui_painting::paint::ImageFilter;

use crate::track::{BlurTrack, TrackTime};

/// The filter of an [`ImageFilterLayer`](crate::ImageFilterLayer) or a
/// [`BackdropFilterLayer`](crate::BackdropFilterLayer): an [`ImageFilter`], or a [`BlurTrack`]
/// the raster side samples at each tick (ADR-0439 §2).
///
/// ```
/// use flui_layer::LayerFilter;
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let blur = ImageFilter::blur(FilterLength::new(4.0));
/// let filter = LayerFilter::from(blur.clone());
/// assert_eq!(filter.widest(), &blur);
/// assert!(filter.track().is_none());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct LayerFilter(Kind);

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// Shared with whoever states it, so a layer built again each frame copies no filter.
    Still(Arc<ImageFilter>),
    Blur(BlurTrack),
}

impl LayerFilter {
    /// The filter at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn at(&self, at: TrackTime) -> Cow<'_, ImageFilter> {
        match &self.0 {
            Kind::Still(filter) => Cow::Borrowed(filter),
            Kind::Blur(track) => Cow::Owned(track.filter_at(at)),
        }
    }

    /// The filter, for a track the [strongest](BlurTrack::widest) of its motion: what is read and
    /// drawn at any time lies within the reach of this one.
    #[inline]
    #[must_use]
    pub fn widest(&self) -> &ImageFilter {
        match &self.0 {
            Kind::Still(filter) => filter,
            Kind::Blur(track) => track.widest(),
        }
    }

    /// The track the filter follows, `None` for one that does not move.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> Option<&BlurTrack> {
        match &self.0 {
            Kind::Still(_) => None,
            Kind::Blur(track) => Some(track),
        }
    }
}

impl From<ImageFilter> for LayerFilter {
    fn from(filter: ImageFilter) -> Self {
        Self(Kind::Still(Arc::new(filter)))
    }
}

impl From<Arc<ImageFilter>> for LayerFilter {
    fn from(filter: Arc<ImageFilter>) -> Self {
        Self(Kind::Still(filter))
    }
}

impl From<BlurTrack> for LayerFilter {
    fn from(track: BlurTrack) -> Self {
        Self(Kind::Blur(track))
    }
}
