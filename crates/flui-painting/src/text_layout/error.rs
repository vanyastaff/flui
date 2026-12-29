//! Ordinary failures while preparing or shaping text.

/// A request that cannot produce valid text geometry.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TextLayoutError {
    /// Authored scaling must be positive and finite.
    #[error("invalid text scale factor: {factor}")]
    InvalidScale {
        /// The authored scale factor.
        factor: f64,
    },
    /// The resolved size is not positive and finite in the shaping backend.
    #[error("font size cannot be represented as a positive finite shaping size: {size}")]
    InvalidFontSize {
        /// The requested logical size, before narrowing.
        size: f64,
    },
    /// The requested line height cannot be represented by the backend.
    #[error("invalid text line height: {height}")]
    InvalidLineHeight {
        /// The requested line height or relative multiplier.
        height: f64,
    },
    /// A finite width constraint cannot be represented by the backend.
    #[error("invalid text width: {width}")]
    InvalidWidth {
        /// The requested width.
        width: f64,
    },
    /// The greatest height of the box is negative or not a number.
    #[error("invalid text height: {height}")]
    InvalidHeight {
        /// The requested height.
        height: f64,
    },
    /// Spacing cannot be represented by the backend.
    #[error("invalid text spacing: {spacing}")]
    InvalidSpacing {
        /// The requested letter or word spacing.
        spacing: f64,
    },
    /// A shift off the baseline cannot be represented by the backend.
    #[error("invalid baseline shift: {shift}")]
    InvalidBaselineShift {
        /// The requested shift, in font sizes.
        shift: f64,
    },
    /// An indent is negative, or cannot be represented by the backend.
    #[error("invalid text indent: {indent}")]
    InvalidIndent {
        /// The requested indent, in font sizes.
        indent: f64,
    },
    /// The measurement does not give one set of dimensions for each measured placeholder.
    #[error("the text has {measured} measured placeholders, and {supplied} were given dimensions")]
    PlaceholderCount {
        /// How many placeholders of the text its caller measures.
        measured: usize,
        /// How many dimensions the measurement gave.
        supplied: usize,
    },
    /// The width or the height of a placeholder's box is negative or has no finite value in the backend.
    #[error("invalid placeholder size: {width} by {height}")]
    InvalidPlaceholderSize {
        /// The width given.
        width: f64,
        /// The height given.
        height: f64,
    },
    /// The baseline of a placeholder's box is above its top or has no finite value in the
    /// backend.
    #[error("invalid placeholder baseline: {offset} below the top of its box")]
    InvalidPlaceholderBaseline {
        /// The distance given, from the top of the box down.
        offset: f64,
    },
    /// A paragraph names a box where its text has no U+FFFC, or out of the order of the text.
    #[error("no placeholder can stand at byte {offset} of the text")]
    InvalidPlaceholderOffset {
        /// The byte named.
        offset: usize,
    },
    /// Shaping or subsequent metric arithmetic produced nonfinite geometry.
    #[error("text layout produced nonfinite geometry")]
    NonFiniteGeometry,
    /// Layout requires text configuration.
    #[error("text must be configured before layout")]
    TextNotSet,
    /// Layout requires a text direction.
    #[error("text direction must be configured before layout")]
    TextDirectionNotSet,
}

/// Check the representation that the backend actually consumes.
#[expect(
    clippy::cast_possible_truncation,
    reason = "validate the shaping conversion"
)]
pub(crate) fn font_size(size: f64) -> Result<f32, TextLayoutError> {
    let narrowed = size as f32;
    if narrowed > 0.0 && narrowed.is_finite() {
        Ok(narrowed)
    } else {
        Err(TextLayoutError::InvalidFontSize { size })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "validate the shaping conversion"
)]
pub(crate) fn width(width: f64) -> Result<f32, TextLayoutError> {
    let narrowed = width as f32;
    if width >= 0.0 && narrowed >= 0.0 && narrowed.is_finite() {
        Ok(narrowed)
    } else {
        Err(TextLayoutError::InvalidWidth { width })
    }
}

/// The greatest height of a box as the lines are fitted to it; `None` where it is no limit.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a height past `f32` limits nothing, as an infinite one"
)]
pub(crate) fn max_height(height: f64) -> Result<Option<f32>, TextLayoutError> {
    if height >= 0.0 {
        Ok(Some(height as f32).filter(|height| height.is_finite()))
    } else {
        Err(TextLayoutError::InvalidHeight { height })
    }
}
