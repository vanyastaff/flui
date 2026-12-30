//! The pixel metric: per-channel difference of two RGBA8 frames.

/// Pixel-by-pixel comparison summary between an actual GPU readback and an
/// expected RGBA8 reference buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct PixelDiff {
    width: u32,
    height: u32,
    max_channel_diff: u8,
    mismatched_pixels: usize,
    mismatch_ratio: f64,
    diff_rgba8: Vec<u8>,
}

impl PixelDiff {
    /// Image width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Image height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Maximum absolute channel difference (`max(|a - e|)`) across all pixels.
    #[must_use]
    pub const fn max_channel_diff(&self) -> u8 {
        self.max_channel_diff
    }

    /// Count of pixels where any channel differed by more than `channel_tolerance`.
    #[must_use]
    pub const fn mismatched_pixels(&self) -> usize {
        self.mismatched_pixels
    }

    /// Fraction (`0.0..=1.0`) of mismatched pixels.
    #[must_use]
    pub const fn mismatch_ratio(&self) -> f64 {
        self.mismatch_ratio
    }

    /// Visual diff RGBA8 buffer (`[255, 0, 128, 255]` on mismatched pixels,
    /// dimmed luma of `expected` elsewhere).
    #[must_use]
    pub fn diff_rgba8(&self) -> &[u8] {
        &self.diff_rgba8
    }

    /// Whether the number of pixels exceeding `channel_tolerance` is at most
    /// `max_mismatched_pixels`.
    #[must_use]
    pub const fn is_within(&self, max_mismatched_pixels: usize) -> bool {
        self.mismatched_pixels <= max_mismatched_pixels
    }
}

/// Two buffers [`try_compare_rgba8`] cannot compare: a length that is not
/// `width * height * 4` bytes, or dimensions whose byte count overflows.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "an RGBA8 comparison of {width}x{height} needs {needed:?} bytes per buffer, \
     got {actual} (actual) and {expected} (expected)"
)]
pub struct SizeMismatch {
    width: u32,
    height: u32,
    /// `None` when `width * height * 4` overflows `usize`.
    needed: Option<usize>,
    actual: usize,
    expected: usize,
}

impl SizeMismatch {
    /// How many pixels each of the two buffers holds.
    pub(super) fn check(
        actual: &[u8],
        expected: &[u8],
        width: u32,
        height: u32,
    ) -> Result<usize, Self> {
        let pixels = (width as usize).checked_mul(height as usize);
        let needed = pixels.and_then(|pixels| pixels.checked_mul(4));
        match (pixels, needed) {
            (Some(pixels), Some(needed)) if [actual.len(), expected.len()] == [needed; 2] => {
                Ok(pixels)
            }
            _ => Err(Self {
                width,
                height,
                needed,
                actual: actual.len(),
                expected: expected.len(),
            }),
        }
    }
}

/// Compares `actual` and `expected` tightly-packed `RGBA8` buffers (`width * height * 4`
/// bytes) under per-channel tolerance `channel_tolerance`.
///
/// # Panics
/// When either buffer is not `width * height * 4` bytes long; [`try_compare_rgba8`]
/// returns that as an error.
#[must_use]
#[expect(
    clippy::panic,
    reason = "documented precondition: both buffers are width * height * 4 bytes; try_compare_rgba8 is the fallible twin"
)]
pub fn compare_rgba8(
    actual: &[u8],
    expected: &[u8],
    width: u32,
    height: u32,
    channel_tolerance: u8,
) -> PixelDiff {
    try_compare_rgba8(actual, expected, width, height, channel_tolerance)
        .unwrap_or_else(|error| panic!("{error}; try_compare_rgba8 reports it as an error"))
}

/// [`compare_rgba8`], with buffers of the wrong length reported as [`SizeMismatch`].
///
/// # Errors
/// [`SizeMismatch`] when either buffer is not `width * height * 4` bytes long.
pub fn try_compare_rgba8(
    actual: &[u8],
    expected: &[u8],
    width: u32,
    height: u32,
    channel_tolerance: u8,
) -> Result<PixelDiff, SizeMismatch> {
    let pixel_count = SizeMismatch::check(actual, expected, width, height)?;

    let mut max_channel_diff = 0u8;
    let mut mismatched_pixels = 0usize;
    let mut diff_rgba8 = Vec::with_capacity(expected.len());

    for (act, exp) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
    {
        let dr = act[0].abs_diff(exp[0]);
        let dg = act[1].abs_diff(exp[1]);
        let db = act[2].abs_diff(exp[2]);
        let da = act[3].abs_diff(exp[3]);
        let dmax = dr.max(dg).max(db).max(da);
        max_channel_diff = max_channel_diff.max(dmax);
        if dmax > channel_tolerance {
            mismatched_pixels += 1;
            diff_rgba8.extend_from_slice(&[255, 0, 128, 255]);
        } else {
            let luma = ((u16::from(exp[0]) + u16::from(exp[1]) + u16::from(exp[2])) / 9) as u8;
            diff_rgba8.extend_from_slice(&[luma, luma, luma, 255]);
        }
    }

    let mismatch_ratio = if pixel_count == 0 {
        0.0
    } else {
        (mismatched_pixels as f64) / (pixel_count as f64)
    };

    Ok(PixelDiff {
        width,
        height,
        max_channel_diff,
        mismatched_pixels,
        mismatch_ratio,
        diff_rgba8,
    })
}
