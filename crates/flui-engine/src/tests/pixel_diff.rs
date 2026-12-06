//! Deterministic RGBA8 pixel comparison for GPU readback tests.

/// Pixel-by-pixel comparison summary between an actual GPU readback and an
/// expected RGBA8 reference buffer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PixelDiff {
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
    pub(crate) const fn width(&self) -> u32 {
        self.width
    }

    /// Image height in pixels.
    #[must_use]
    pub(crate) const fn height(&self) -> u32 {
        self.height
    }

    /// Maximum absolute channel difference (`max(|a - e|)`) across all pixels.
    #[must_use]
    pub(crate) const fn max_channel_diff(&self) -> u8 {
        self.max_channel_diff
    }

    /// Count of pixels where any channel differed by more than `channel_tolerance`.
    #[must_use]
    pub(crate) const fn mismatched_pixels(&self) -> usize {
        self.mismatched_pixels
    }

    /// Fraction (`0.0..=1.0`) of mismatched pixels.
    #[must_use]
    pub(crate) const fn mismatch_ratio(&self) -> f64 {
        self.mismatch_ratio
    }

    /// Visual diff RGBA8 buffer (`[255, 0, 128, 255]` on mismatched pixels,
    /// dimmed luma of `expected` elsewhere).
    #[must_use]
    pub(crate) fn diff_rgba8(&self) -> &[u8] {
        &self.diff_rgba8
    }

    /// Whether the number of pixels exceeding `channel_tolerance` is at most
    /// `max_mismatched_pixels`.
    #[must_use]
    pub(crate) const fn is_within(&self, max_mismatched_pixels: usize) -> bool {
        self.mismatched_pixels <= max_mismatched_pixels
    }
}

/// Compares `actual` and `expected` tightly-packed `RGBA8` buffers (`width * height * 4`
/// bytes) under per-channel tolerance `channel_tolerance`.
#[must_use]
pub(crate) fn compare_rgba8(
    actual: &[u8],
    expected: &[u8],
    width: u32,
    height: u32,
    channel_tolerance: u8,
) -> PixelDiff {
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .expect("RGBA8 buffer dimensions overflow usize");
    let expected_bytes = pixel_count
        .checked_mul(4)
        .expect("RGBA8 buffer dimensions overflow usize");
    assert_eq!(
        actual.len(),
        expected_bytes,
        "actual RGBA8 buffer length mismatch"
    );
    assert_eq!(
        expected.len(),
        expected_bytes,
        "expected RGBA8 buffer length mismatch"
    );

    let mut max_channel_diff = 0u8;
    let mut mismatched_pixels = 0usize;
    let mut diff_rgba8 = Vec::with_capacity(expected_bytes);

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

    PixelDiff {
        width,
        height,
        max_channel_diff,
        mismatched_pixels,
        mismatch_ratio,
        diff_rgba8,
    }
}
