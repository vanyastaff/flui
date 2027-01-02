//! [`LaidOutText`]: compile-time witness that a [`TextPainter`] holds a
//! committed layout for its current text.
//!
//! Acquired through [`TextPainter::as_laid_out`],
//! [`TextPainter::layout_checked`], or
//! [`TextMeasurement::layout_checked`](super::TextMeasurement::layout_checked).
//! [`TextPainter::as_laid_out`] borrows `&'a TextPainter` immutably, while
//! [`TextPainter::layout_checked`] and `TextMeasurement::layout_checked`
//! extend `&'a mut TextPainter` for `'a` (exposing shared painter access via
//! [`LaidOutText::painter`]). In both cases, layout-invalidating setters
//! (`set_text`, `set_max_lines`, `mark_needs_layout`) cannot compile while the
//! witness is live, and metric, cursor, baseline and paint queries run without
//! unlaid-out state panics or fallible `Option` checks.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable
)]

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};

use super::decor::SpanDecor;
use super::footprint::Footprint;
use super::paint::paint_laid_out;
use super::side_step::Paragraph;
use super::{TextConstraints, TextLayoutCache, TextPainter, built_once};
use crate::canvas::Canvas;
use crate::display_list::{ShapedParagraph, UNFILLED};
use crate::styling::Color;
use crate::typography::{
    InlineSpan, LineMetrics, LineSide, PlaceholderOrdinal, TextBaseline, TextBox, TextDecoration,
    TextLineBounds, TextLineLayout, TextPosition, TextRange,
};

/// Borrowed proof that a [`TextPainter`] holds a valid committed layout for its
/// current [`InlineSpan`].
///
/// Queries on `LaidOutText` read the committed layout directly without
/// unlaid-out state panics or fallible `Option` checks.
#[derive(Clone, Copy, Debug)]
pub struct LaidOutText<'a> {
    pub(super) painter: &'a TextPainter,
    pub(super) text: &'a InlineSpan,
    pub(super) cache: &'a TextLayoutCache,
}

const _: () = assert!(size_of::<LaidOutText<'_>>() == 3 * size_of::<usize>());

impl<'a> LaidOutText<'a> {
    /// Returns the underlying [`TextPainter`].
    #[inline]
    #[must_use]
    pub const fn painter(self) -> &'a TextPainter {
        self.painter
    }

    /// Returns the styled text span that was laid out.
    #[inline]
    #[must_use]
    pub const fn text(self) -> &'a InlineSpan {
        self.text
    }

    /// Returns the box constraints this layout was committed against.
    #[inline]
    #[must_use]
    pub const fn constraints(self) -> TextConstraints {
        self.cache.constraints
    }

    /// Returns the computed size of the laid-out text.
    #[inline]
    #[must_use]
    pub const fn size(self) -> Size<f64> {
        self.cache.size
    }

    /// Returns the computed width of the laid-out text.
    #[inline]
    #[must_use]
    pub const fn width(self) -> f64 {
        self.cache.size.width
    }

    /// Returns the computed height of the laid-out text.
    #[inline]
    #[must_use]
    pub const fn height(self) -> f64 {
        self.cache.size.height
    }

    /// Returns the distance from the top of the text box to `baseline`.
    #[must_use]
    pub fn compute_distance_to_actual_baseline(self, baseline: TextBaseline) -> f64 {
        let metrics = self.cache.layout.metrics();
        match baseline {
            TextBaseline::Alphabetic => metrics.alphabetic_baseline,
            TextBaseline::Ideographic => metrics.ideographic_baseline,
        }
    }

    /// Vertical drop needed to align the first glyph with its own face's line.
    #[must_use]
    pub fn first_glyph_drop(self) -> f64 {
        f64::from(self.cache.layout.first_glyph_drop())
    }

    /// Whether lines were truncated by `max_lines` or an ellipsis.
    #[must_use]
    pub fn did_exceed_max_lines(self) -> bool {
        self.cache.layout.metrics().truncated
    }

    /// Whether any laid-out line or span background reaches outside `size`.
    #[must_use]
    pub fn overflows(self, size: Size<f64>) -> bool {
        let painted = self.cache.decor.as_deref().is_some_and(SpanDecor::fills);
        !self.cache.layout.stands_in(size, painted)
    }

    /// Returns the shaped glyph runs that [`Self::paint`] draws.
    #[must_use]
    pub fn shaped(self) -> Arc<ShapedParagraph> {
        Arc::clone(built_once(&self.cache.paragraph, || {
            self.cache.layout.painted(&self.cache.fills)
        }))
    }

    /// Returns the top-left offset of the caret at `position`.
    #[must_use]
    pub fn offset_for_caret(self, position: TextPosition) -> Offset<f64> {
        self.cache.layout.caret(position)
    }

    /// Returns the grapheme text position nearest `offset`.
    #[must_use]
    pub fn position_for_offset(self, offset: Offset<f64>) -> TextPosition {
        self.cache.layout.position_at(offset)
    }

    /// Returns the line index on which the caret at `position` is painted.
    #[must_use]
    pub fn line_of(self, position: TextPosition) -> usize {
        self.cache.layout.line_of(position)
    }

    /// Returns the bounds and byte range of `line`, or `None` past the last line.
    #[must_use]
    pub fn line_bounds(self, line: usize) -> Option<TextLineBounds> {
        self.cache.layout.line_bounds(line)
    }

    /// Returns the range of line indices intersecting `top..bottom`.
    #[must_use]
    pub fn lines_between(self, top: f64, bottom: f64) -> Range<usize> {
        self.cache.layout.lines_between(top, bottom)
    }

    /// Returns metrics for each kept line.
    #[must_use]
    pub fn line_metrics(self) -> Vec<LineMetrics> {
        self.cache.layout.line_metrics()
    }

    /// Returns each kept line's directional runs and grapheme clusters.
    #[must_use]
    pub fn line_layouts(self) -> &'a [TextLineLayout] {
        self.cache.layout.line_layouts()
    }

    /// Returns visual selection boxes covering `start..end`.
    #[must_use]
    pub fn boxes_for_selection(self, start: usize, end: usize) -> Vec<TextBox> {
        self.cache.layout.boxes(TextRange::new(start, end))
    }

    /// Iterates byte ranges replaced by ellipses, in document order.
    pub fn hidden_text(self) -> impl Iterator<Item = Range<usize>> + 'a {
        self.cache.layout.hidden_text()
    }

    /// Returns the word boundary enclosing `position`.
    #[must_use]
    pub fn word_boundary(self, position: TextPosition) -> TextRange {
        self.cache.layout.word_boundary(position)
    }

    /// Returns placed rectangles for all measured placeholders in ordinal order.
    #[must_use]
    pub fn placeholder_rects(self) -> &'a [Option<Rect<f64>>] {
        self.cache
            .placeholders
            .of(Some(self.text), &self.cache.layout)
    }

    /// Returns the placed rectangle of the measured placeholder at `ordinal`.
    #[must_use]
    pub fn placeholder_rect(self, ordinal: PlaceholderOrdinal) -> Option<Rect<f64>> {
        self.placeholder_rects()
            .get(ordinal.index())
            .copied()
            .flatten()
    }

    /// Moves a caret at `from` one visual step toward `side`.
    #[must_use]
    pub fn step_to_side(
        self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        Paragraph(self).step_caret(from, side, unit)
    }

    /// Returns the caret position at the `side` edge of `range` when painted on one line.
    #[must_use]
    pub fn painted_edge(self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        self.cache.layout.painted_edge(range, side)
    }

    /// Returns the paragraph reading direction at `position`.
    #[must_use]
    pub fn reading_direction(self, position: TextPosition) -> TextDirection {
        Paragraph(self).reading_at(self.line_of(position))
    }

    /// Returns tight glyph ink bounds when known without building a display list.
    #[must_use]
    pub fn ink_bounds(self) -> Option<Rect<f64>> {
        if self.cache.decor.is_some() || !self.cache.layout.knows_ink() {
            return None;
        }
        let outline = Footprint::of(&self.cache.layout).glyphs_at(Offset::ZERO)?;
        outline.extent.covering_rect()
    }

    /// Paints the laid-out text onto `canvas` at `offset`.
    pub fn paint(self, canvas: &mut Canvas, offset: Offset<f64>) {
        paint_laid_out(canvas, self.cache, self.text.style(), offset, UNFILLED, &[]);
    }

    /// Paints the laid-out text using `color` where neither root nor span sets a fill.
    pub fn paint_with_root_color(self, canvas: &mut Canvas, offset: Offset<f64>, color: Color) {
        paint_laid_out(canvas, self.cache, self.text.style(), offset, color, &[]);
    }

    /// Paints the laid-out text with additional ranged decorations.
    ///
    /// `ranges` must be sorted in text order and non-overlapping, matching
    /// [`TextPainter::paint_with_decorations`].
    pub fn paint_with_decorations(
        self,
        canvas: &mut Canvas,
        offset: Offset<f64>,
        ranges: &[(Range<usize>, TextDecoration)],
    ) {
        paint_laid_out(
            canvas,
            self.cache,
            self.text.style(),
            offset,
            UNFILLED,
            ranges,
        );
    }
}
