//! A generated font of one thin letter, for the tests of a letter drawn large.

use super::font_file::font_of_corners;

/// Builds a font of 1000 units an em whose `'A'` is one slanted stroke, `across` units wide along its foot:
/// from (50, 0) up to (650, 700). Family name `Stroke`. A consumer's test draws the same four corners as a
/// path and reads whether a renderer draws the letter where it lies.
#[must_use]
pub fn stroke_font(across: i16) -> Vec<u8> {
    let corners = [(50, 0), (650, 700), (650 + across, 700), (50 + across, 0)];
    font_of_corners('A', "Stroke", corners, Vec::new())
}
