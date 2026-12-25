//! The motion of a blur's strength.

use std::sync::Arc;

use flui_painting::paint::{FilterLength, ImageFilter, TileMode};

use super::{MotionTrack, TrackTime};

/// A Gaussian blur whose standard deviation, the same along both axes, follows a motion track
/// (ADR-0439 §2). A motion that goes below zero blurs nothing there.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::{BlurTrack, CubicBezier, CubicBezierTrack, TrackTime};
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let clear = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, 8.0, 0.0)?;
/// let blur = BlurTrack::new(clear.into());
///
/// let half = blur.filter_at(start.saturating_add(length / 2));
/// assert_eq!(half, ImageFilter::blur(FilterLength::new(4.0)));
/// assert_eq!(blur.widest(), &ImageFilter::blur(FilterLength::new(8.0)));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BlurTrack(Arc<Motion>);

/// Shared, so a paint and the layers built from it copy a pointer.
#[derive(Debug, PartialEq)]
struct Motion {
    sigma: MotionTrack,
    widest: ImageFilter,
    tile_mode: TileMode,
}

impl BlurTrack {
    /// A blur of standard deviation `sigma` with transparent edges.
    #[must_use]
    pub fn new(sigma: MotionTrack) -> Self {
        Self::with_tile_mode(sigma, TileMode::Decal)
    }

    /// A blur of standard deviation `sigma` that reads past the edges of its input as `tile_mode`
    /// says: for glass, the edges of what is behind it.
    #[must_use]
    pub fn with_tile_mode(sigma: MotionTrack, tile_mode: TileMode) -> Self {
        let (_, strongest) = sigma.extent();
        Self(Arc::new(Motion {
            widest: blur(strongest, tile_mode),
            sigma,
            tile_mode,
        }))
    }

    /// The motion of the standard deviation.
    #[must_use]
    pub fn sigma(&self) -> &MotionTrack {
        &self.0.sigma
    }

    /// The first time from which it holds its resting deviation.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.0.sigma.settles_at()
    }

    /// The blur at `at`.
    #[must_use]
    pub fn filter_at(&self, at: TrackTime) -> ImageFilter {
        blur(self.0.sigma.evaluate(at).value, self.0.tile_mode)
    }

    /// The strongest blur of the whole motion: what it draws at any time lies within the reach
    /// of this one.
    #[must_use]
    pub fn widest(&self) -> &ImageFilter {
        &self.0.widest
    }
}

fn blur(sigma: f64, tile_mode: TileMode) -> ImageFilter {
    // A value of a track is finite, and one below zero is no length: it blurs nothing.
    let sigma = FilterLength::try_new(sigma).unwrap_or(FilterLength::ZERO);
    ImageFilter::blur_with_tile_mode(sigma, sigma, tile_mode)
}
