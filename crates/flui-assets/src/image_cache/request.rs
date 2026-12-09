//! [`ImageRequest`]: the size a load keeps of a source, asked for before the
//! source's size is known.

use std::fmt;
use std::sync::Arc;

/// The size a load keeps a source's pixels at, given the source's size in
/// pixels (ADR-0422 §3).
type SizeFor = dyn Fn((u32, u32)) -> (u32, u32) + Send + Sync;

/// What size of a source an [`ImageCache::load`](super::ImageCache::load) is
/// asked to keep.
///
/// The size kept depends on the source's own, which is known only once its
/// header is read, so a request is a function of it: the decode calls it on
/// the compute lane, after the source has decoded. Every request for one
/// source shares one entry and one load, and the decode keeps the largest
/// size, per axis, that the requests joined to it need.
///
/// ```
/// use flui_assets::ImageRequest;
///
/// // Half the source on each axis.
/// let half = ImageRequest::new(|(width, height)| (width / 2, height / 2));
/// assert_eq!(half.decode_size((400, 300)), (200, 150));
/// assert_eq!(ImageRequest::full().decode_size((400, 300)), (400, 300));
/// ```
#[derive(Clone)]
pub struct ImageRequest {
    /// `None` keeps the source.
    size_for: Option<Arc<SizeFor>>,
}

impl ImageRequest {
    /// Keep the source at its own size: what a caller with no layout size
    /// asks for, or content shown under a zoom.
    #[must_use]
    pub const fn full() -> Self {
        Self { size_for: None }
    }

    /// Keep the size `size_for` answers for the source's size in pixels.
    ///
    /// It runs on the thread that decodes, and on the thread that asks the
    /// cache whether its entry covers the request, once the source's size is
    /// known; an axis it answers outside `1..=source` is clamped into it.
    #[must_use]
    pub fn new(size_for: impl Fn((u32, u32)) -> (u32, u32) + Send + Sync + 'static) -> Self {
        Self {
            size_for: Some(Arc::new(size_for)),
        }
    }

    /// The size in pixels kept of a source of `source` pixels, each axis in
    /// `1..=source` (`1` for an axis of zero).
    #[must_use]
    pub fn decode_size(&self, source: (u32, u32)) -> (u32, u32) {
        let Some(size_for) = &self.size_for else {
            return (source.0.max(1), source.1.max(1));
        };
        let (width, height) = size_for(source);
        (
            width.clamp(1, source.0.max(1)),
            height.clamp(1, source.1.max(1)),
        )
    }
}

impl Default for ImageRequest {
    /// [`ImageRequest::full`].
    fn default() -> Self {
        Self::full()
    }
}

/// Whether the request keeps the source in full or sizes it: the function
/// itself has no printable form.
impl fmt::Debug for ImageRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.size_for.is_some() {
            "ImageRequest::new(..)"
        } else {
            "ImageRequest::full()"
        })
    }
}
