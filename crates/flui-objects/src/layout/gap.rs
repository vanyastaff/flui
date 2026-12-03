//! The gap a box keeps between two of its children, read from a spacing its configuration
//! takes as any `f64`.

/// `spacing` as a gap between two children: itself when it is finite and not negative, else 0.
/// A non-finite gap would publish non-finite geometry and a negative one would lay children
/// over each other, out of the extent the box measures them by: with 0 no two children overlap.
pub(crate) fn gap(spacing: f64) -> f64 {
    if spacing.is_finite() && spacing > 0.0 {
        spacing
    } else {
        0.0
    }
}
