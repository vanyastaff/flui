//! What size of a source a decode keeps ([`ImageRequest`], [`decode_step`])
//! and what it answers ([`DecodedImage`]), ADR-0422 §3, §5, §8.
//!
//! Apart from the decoder (the `decode` feature): a widget builds a request
//! and a custom image provider answers one whether or not this build decodes.

use std::fmt;
use std::sync::Arc;

use super::image::Image;

/// The size a decode keeps a source's pixels at, given the source's size in
/// pixels (ADR-0422 §3).
type SizeFor = dyn Fn((u32, u32)) -> (u32, u32) + Send + Sync;

/// What size of a source a decode is asked to keep.
///
/// The size kept depends on the source's own, which is known only once its
/// header is read, so a request is a function of it: a decode calls it after
/// the source has decoded. `flui_assets::ImageCache::load` keeps one entry
/// per source, and decodes it at the largest size, per axis, that the
/// requests joined to its load need.
///
/// ```
/// use flui_painting::paint::ImageRequest;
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

    /// Whether this request asks for the source at its full original size
    /// without invoking a custom sizing closure.
    #[must_use]
    pub const fn is_full(&self) -> bool {
        self.size_for.is_none()
    }

    /// Keep the size `size_for` answers for the source's size in pixels.
    ///
    /// It runs on the thread that decodes, and on the thread that asks a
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

/// A decode kept at a size of its own: the pixels, and the size in pixels of
/// the source they were reduced from.
///
/// A reader lays the image out by `source_size`, so a reduced decode takes
/// the box the full one would (ADR-0422 §6), and draws `pixels` over the
/// rectangle the full source would fill.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DecodedImage {
    /// The decoded pixels, at most `source_size` on each axis.
    pub pixels: Image,
    /// The source's size in pixels as it is shown: its header's, on their other axes for a
    /// photo stored on its side.
    pub source_size: (u32, u32),
}

impl DecodedImage {
    /// `pixels` decoded from a source of `source_size` pixels, which a provider that answers
    /// for the display size makes smaller.
    #[must_use]
    pub const fn new(pixels: Image, source_size: (u32, u32)) -> Self {
        Self {
            pixels,
            source_size,
        }
    }

    /// `pixels` decoded at the source's own size: what a provider that
    /// cannot choose a size answers.
    #[must_use]
    pub fn full(pixels: Image) -> Self {
        Self {
            source_size: (pixels.width(), pixels.height()),
            pixels,
        }
    }

    /// Whether these pixels hold at least `size` on each axis.
    #[must_use]
    pub fn covers(&self, size: (u32, u32)) -> bool {
        self.pixels.width() >= size.0 && self.pixels.height() >= size.1
    }
}

/// The steps within a halving, `2^(-i/4)` for `i` in `0..4`: each step is
/// `2^(-1/4)` of the one before, so a kept axis is at most about 19 % larger
/// than drawn, plus the pixel its ceiling rounds up. A whole halving is a
/// multiplication by one half, exact in `f64`, so a step at a power of two
/// of the source is exact on every target.
const STEPS_IN_A_HALVING: [f64; 4] = [
    1.0,
    0.840_896_415_253_714_5,
    std::f64::consts::FRAC_1_SQRT_2,
    0.594_603_557_501_360_5,
];

/// The pixels an axis of `source` pixels keeps when it is drawn over `drawn`
/// device pixels: the smallest `ceil(source × 2^(-k/4))`, `k ≥ 0`, that is at
/// least `drawn`; one pixel or more for a source of one pixel or more.
///
/// `drawn` at or past `source`, `+∞` or NaN keeps the source; zero, negative
/// or `-∞` keeps one pixel.
#[must_use]
pub fn decode_step(source: u32, drawn: f64) -> u32 {
    if drawn.is_nan() {
        return source;
    }
    let mut kept = source;
    // `source × 2^(-⌊k / 4⌋)`: the whole halvings of step `k`.
    let mut halved = f64::from(source);
    // A step of a source of one pixel or more is the ceiling of a positive
    // value, so never below one; 32 halvings take a `u32` axis to one pixel,
    // past which every step is one.
    for step in 1..=STEPS_IN_A_HALVING.len() * 32 {
        let within = step % STEPS_IN_A_HALVING.len();
        if within == 0 {
            halved *= 0.5;
        }
        let next = (halved * STEPS_IN_A_HALVING[within]).ceil();
        if next < drawn {
            break;
        }
        // `next` is at most `source` and at least one, so it fits.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "next lies in 1..=source, a u32"
        )]
        {
            kept = next as u32;
        }
    }
    kept
}
