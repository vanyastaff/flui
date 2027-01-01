//! Rich Text Example
//!
//! This module demonstrates advanced text painting features including:
//! - Multi-style text spans
//! - Cursor positioning and hit testing
//! - Text selection
//! - RTL and bidirectional text
//! - Line metrics

use flui_foundation::TextDirection;
use flui_painting::TextPainter;
use flui_painting::{
    styling::Color,
    typography::{InlineSpan, TextSpan, TextStyle},
};

/// A text context over a fresh collection, lent to each measurement.
fn text_ctx() -> flui_painting::TextContext {
    flui_painting::TextContext::new(&flui_painting::FontCollection::new())
}

// ============================================================================
// Example: Basic Rich Text
// ============================================================================

// ============================================================================
// Example: Cursor Positioning
// ============================================================================

// ============================================================================
// Example: Hit Testing
// ============================================================================

// ============================================================================
// Example: Text Selection
// ============================================================================

// ============================================================================
// Example: Word Boundary
// ============================================================================

// ============================================================================
// Example: Line Metrics
// ============================================================================

// ============================================================================
// Example: RTL Text
// ============================================================================

/// Demonstrates mixed LTR/RTL text.
#[test]
pub(crate) fn example_bidirectional_text() {
    // Mixed English and Hebrew
    let mixed_text = "Hello שלום World עולם";

    let span = TextSpan::new(mixed_text).with_style(
        TextStyle::new()
            .with_font_size(16.0)
            .with_color(Color::BLACK),
    );

    let mut painter = TextPainter::new()
        .with_text(InlineSpan::new(span))
        .with_text_direction(TextDirection::Ltr); // Base direction LTR

    painter
        .layout(&mut text_ctx(), 0.0, 400.0)
        .expect("valid fixture lays out");

    // Should layout successfully
    assert!(painter.width() > 0.0);
    assert!(painter.height() > 0.0);
}

// ============================================================================
// Example: Text Direction Detection
// ============================================================================

// ============================================================================
// Example: Max Lines and Ellipsis
// ============================================================================

// ============================================================================
// Example: Accessibility Scaling
// ============================================================================

// ============================================================================
// Example: Painting to Canvas
// ============================================================================

// ============================================================================
// Example: Nested Text Spans
// ============================================================================

// ============================================================================
// Example: Styled Text Builder Pattern
// ============================================================================
