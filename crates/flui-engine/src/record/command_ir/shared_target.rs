//! A target that several layers draw their contents into.

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::PendingOpacityLayer;
use crate::record::ink::PixelBox;

/// What a layer that may draw with others ([`crate::record::layer_share`]) draws its content into.
#[derive(Debug, Clone)]
pub(crate) enum SharedTarget {
    /// Its own target, which holds the contents of those that joined it as well.
    Holds {
        /// The region it holds, in device coordinates: every layer's.
        bounds: Rect<f64>,
        /// The pixels of each layer, its own first. None of them meet.
        parts: SmallVec<[PixelBox; 1]>,
        /// How many texels the textures of what lies inside those layers hold together.
        texels: f64,
    },
    /// The target of an earlier layer, at this place among the items around both. Its own content is
    /// drawn there, and its quad where the layer stands.
    Of(usize),
}

impl PendingOpacityLayer {
    /// The region its target holds: its own, and that of every layer that draws in it.
    pub(crate) fn target(&self) -> Rect<f64> {
        match &self.shared {
            Some(SharedTarget::Holds { bounds, .. }) => *bounds,
            Some(SharedTarget::Of(_)) | None => self.bounds,
        }
    }
}
