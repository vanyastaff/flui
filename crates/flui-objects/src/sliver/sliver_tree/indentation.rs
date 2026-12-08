//! How far a tree sliver sets a row in for each level of its depth.

/// The cross-axis inset of one level of a tree, in logical pixels: a row at depth `d` is set
/// in by `d` times it, and laid out in the cross-axis extent left after that.
///
/// The inset of a row is clamped to the sliver's cross-axis extent, so a deep row is laid out
/// at zero width rather than past the trailing edge.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct TreeIndentation(f64);

/// [`TreeIndentation::try_new`] refused a value that is negative or not finite.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a tree indentation must be finite and not negative, got {0}")]
pub struct TreeIndentationError(pub f64);

impl TreeIndentation {
    /// Rows set in by 10 logical pixels per level.
    pub const STANDARD: Self = Self(10.0);

    /// Rows not set in at all.
    pub const NONE: Self = Self(0.0);

    /// An indentation of `per_level` logical pixels per level.
    ///
    /// # Errors
    ///
    /// [`TreeIndentationError`] when `per_level` is negative or not finite.
    pub fn try_new(per_level: f64) -> Result<Self, TreeIndentationError> {
        if per_level.is_finite() && per_level >= 0.0 {
            Ok(Self(per_level))
        } else {
            Err(TreeIndentationError(per_level))
        }
    }

    /// The inset of one level, in logical pixels.
    #[must_use]
    pub const fn per_level(self) -> f64 {
        self.0
    }

    /// The inset of a row at `depth` in a sliver `cross_axis_extent` across: `depth` levels,
    /// at most the whole extent.
    #[must_use]
    pub fn inset(self, depth: usize, cross_axis_extent: f64) -> f64 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a depth past 2^53 levels is rounded, and its inset is clamped to the extent either way"
        )]
        let levels = depth as f64;
        (levels * self.0).min(cross_axis_extent).max(0.0)
    }
}

impl Default for TreeIndentation {
    fn default() -> Self {
        Self::STANDARD
    }
}
