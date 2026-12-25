//! The exact Gaussian the blur tests hold drawn pixels to: f64, one weight a
//! texel, over a line a tile mode extends. It halves nothing and cuts nothing
//! that shows, so it shares neither a rule nor a defect with the renderer.

use flui_painting::paint::TileMode;

/// The value of `line` at texel `at`, which may lie past either end, as
/// `tile_mode` extends it.
pub(crate) fn extended(line: &[f64], tile_mode: TileMode, at: i64) -> f64 {
    let length = i64::try_from(line.len()).expect("a test line");
    let inside = match tile_mode {
        TileMode::Decal => at,
        TileMode::Clamp => at.clamp(0, length - 1),
        TileMode::Repeat => at.rem_euclid(length),
        TileMode::Mirror => {
            let folded = at.rem_euclid(2 * length);
            folded.min(2 * length - 1 - folded)
        }
    };
    usize::try_from(inside)
        .ok()
        .and_then(|inside| line.get(inside).copied())
        .unwrap_or(0.0)
}

/// `line`, extended by `tile_mode` and blurred by `sigma` texels, at texel
/// `at`.
pub(crate) fn blurred(line: &[f64], tile_mode: TileMode, sigma: f64, at: i64) -> f64 {
    if sigma <= 0.0 {
        return extended(line, tile_mode, at);
    }
    #[expect(clippy::cast_possible_truncation, reason = "a test sigma is small")]
    let reach = (8.0 * sigma).ceil() as i64;
    let mut sum = 0.0;
    let mut weights = 0.0;
    for offset in -reach..=reach {
        #[expect(clippy::cast_precision_loss, reason = "a texel of a test line")]
        let weight = (-0.5 * (offset as f64 / sigma).powi(2)).exp();
        sum += weight * extended(line, tile_mode, at + offset);
        weights += weight;
    }
    sum / weights
}
