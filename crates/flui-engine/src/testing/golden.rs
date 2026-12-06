//! Deterministic RGBA8 golden-image comparison and pixel-diff generation for
//! 2D, 3D PBR, and 2D-in-3D regression suites.

/// Pixel-by-pixel comparison report between an actual GPU readback and a
/// reference golden buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct GoldenDiff {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Maximum absolute channel difference (`max(|a - e|)`) across all pixels.
    pub max_channel_diff: u8,
    /// Count of pixels where any channel differed by more than `channel_tolerance`.
    pub mismatched_pixels: usize,
    /// Fraction (`0.0..=1.0`) of mismatched pixels.
    pub mismatch_ratio: f64,
    /// Visual diff RGBA8 image (`[255, 0, 128, 255]` on mismatched pixels, dimmed
    /// grayscale of `expected` elsewhere).
    pub diff_rgba8: Vec<u8>,
}

impl GoldenDiff {
    /// Whether the number of pixels exceeding `channel_tolerance` is at most
    /// `max_mismatched_pixels`.
    #[must_use]
    pub const fn is_within(&self, max_mismatched_pixels: usize) -> bool {
        self.mismatched_pixels <= max_mismatched_pixels
    }
}

/// Compares `actual` and `expected` tightly-packed `RGBA8` buffers (`width * height * 4`
/// bytes) under per-channel tolerance `channel_tolerance`.
///
/// # Panics
/// Panics if either slice length differs from `width * height * 4`.
#[must_use]
pub fn compare_rgba8_golden(
    actual: &[u8],
    expected: &[u8],
    width: u32,
    height: u32,
    channel_tolerance: u8,
) -> GoldenDiff {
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

    GoldenDiff {
        width,
        height,
        max_channel_diff,
        mismatched_pixels,
        mismatch_ratio,
        diff_rgba8,
    }
}
