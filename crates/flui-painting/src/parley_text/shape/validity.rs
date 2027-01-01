//! Refusing a layout that holds a number which is not finite.

use parley::layout::{PositionedInlineBox, PositionedLayoutItem};

use super::ParagraphLayout;
use crate::text_layout::TextLayoutError;

/// Refuses a layout whose metrics or lines are not finite.
pub(super) fn validate_lines(paragraph: &ParagraphLayout) -> Result<(), TextLayoutError> {
    let lines = &paragraph.lines;
    let (min, max) = paragraph.shaping.content_widths();
    let finite = [min, max].into_iter().all(f32::is_finite)
        && [
            paragraph.alignment_width,
            lines.reach,
            lines.widest,
            lines.height,
            lines.alphabetic_baseline,
            lines.ideographic_baseline,
        ]
        .into_iter()
        .all(f32::is_finite)
        && paragraph.shaping.laid_out().lines().all(|line| {
            let metrics = line.metrics();
            [
                metrics.line_height,
                metrics.baseline,
                metrics.offset,
                metrics.advance,
                metrics.hanging_advance,
                metrics.inline_min_coord,
                metrics.inline_max_coord,
                metrics.block_min_coord,
                metrics.block_max_coord,
                metrics.content_block_min_coord,
                metrics.content_block_max_coord,
                metrics.indent,
            ]
            .into_iter()
            .all(f32::is_finite)
        });
    finite
        .then_some(())
        .ok_or(TextLayoutError::NonFiniteGeometry)
}

/// Refuses a layout that places a glyph or a box nowhere finite. Asked of a new shaping, and of
/// one whose boxes have other sizes, alone: breaking it again moves the clusters between the
/// lines and shapes only the ones at
/// a line's edge anew, in the same faces and sizes, and [`validate_lines`] still
/// refuses a line whose advance or place is not finite.
pub(super) fn validate_items(paragraph: &ParagraphLayout) -> Result<(), TextLayoutError> {
    let finite = paragraph
        .shaping
        .laid_out()
        .lines()
        .flat_map(|line| line.items())
        .all(|item| match item {
            PositionedLayoutItem::GlyphRun(run) => {
                run.baseline().is_finite()
                    && run.advance().is_finite()
                    && run.positioned_glyphs().all(|glyph| {
                        glyph.x.is_finite() && glyph.y.is_finite() && glyph.advance.is_finite()
                    })
            }
            PositionedLayoutItem::InlineBox(placed) => {
                let PositionedInlineBox {
                    x,
                    y,
                    width,
                    height,
                    ..
                } = placed;
                [x, y, width, height].into_iter().all(f32::is_finite)
            }
        });
    finite
        .then_some(())
        .ok_or(TextLayoutError::NonFiniteGeometry)
}
