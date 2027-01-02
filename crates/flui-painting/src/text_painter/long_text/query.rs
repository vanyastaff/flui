//! Where things are in the text: every answer is one block's, moved to where the
//! block lies.

use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};

use super::blocks::{Block, LaidBlock, LinesMemo};
use super::{LayoutValidity, LongTextPainter, first_baseline};
use crate::parley_text::{Beside, RunBeside};
use crate::text_boundaries::word_at;
use crate::typography::{
    LineSide, PlaceholderOrdinal, TextBaseline, TextBox, TextLineBounds, TextLineLayout,
    TextPosition, TextRange,
};

/// Some lines of a [`LongTextPainter`]'s text as the layout they came from
/// describes them: counted from their own first byte and top.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct LineLayouts<'a> {
    /// The byte of the text the lines count theirs from.
    pub start: usize,
    /// How far down the text the lines count their tops from.
    pub top: f64,
    /// The text the lines hold, their breaks included.
    pub text: &'a str,
    /// The lines.
    pub lines: &'a [TextLineLayout],
    /// What the last reader of these lines kept of them.
    pub memo: &'a LinesMemo,
}

impl LongTextPainter {
    /// How large the last layout made the text.
    #[expect(clippy::panic, reason = "documented precondition: layout() runs first")]
    fn measured(&self, query: &str) -> Size<f64> {
        match &self.layout_validity {
            LayoutValidity::Whole(_, size) => *size,
            LayoutValidity::InPart(_) | LayoutValidity::No => panic!(
                "BUG: LongTextPainter::layout() must be called before {query}() and after every \
                 change of the text or a setting that shapes it"
            ),
        }
    }

    /// Block `index` with its layout, once [`measured`](Self::measured) has said that
    /// there is one.
    #[expect(
        clippy::expect_used,
        reason = "a layout is whole or it is not read (ADR-0492 §4)"
    )]
    pub(super) fn laid(&self, index: usize) -> (&Block, &LaidBlock) {
        let block = &self.blocks.all()[index];
        let laid = block
            .laid
            .as_ref()
            .expect("BUG: every block of a text with a layout has one");
        (block, laid)
    }

    /// The block a caret at `position` is painted in, and the position in it. At
    /// a cut, which is after a hard break, that is the block after it whatever
    /// the affinity.
    fn locate(&self, position: TextPosition, query: &str) -> (&Block, &LaidBlock, TextPosition) {
        let _ = self.measured(query);
        let offset = self
            .text
            .floor_char_boundary(position.offset.min(self.text.len()));
        let (block, laid) = self.laid(self.blocks.holding(offset));
        let position = TextPosition::new(offset - block.start, position.affinity);
        (block, laid, position)
    }

    // ===== Metrics =====

    /// The text's size: as wide as its widest line, or as the layout's least
    /// width.
    ///
    /// # Panics
    ///
    /// This and every query below but [`word_boundary`](Self::word_boundary) panic
    /// without a [layout](Self::has_layout).
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        self.measured("size")
    }

    /// Where the text's first line has its `baseline`, from the top.
    #[must_use]
    pub fn first_baseline(&self, baseline: TextBaseline) -> f64 {
        let _ = self.measured("first_baseline");
        first_baseline(&self.laid(0).1.layout, baseline)
    }

    /// Where the last layout put the measured placeholder at `ordinal`, from the top-left of the
    /// text: `None` for an ordinal the text does not hold.
    #[must_use]
    pub fn placeholder_rect(&self, ordinal: PlaceholderOrdinal) -> Option<Rect<f64>> {
        let _ = self.measured("placeholder_rect");
        let index = ordinal.index();
        let offset = *self.placeholders.get(index)?;
        let (block, laid) = self.laid(self.blocks.holding(offset));
        let first = self.placeholders.partition_point(|&at| at < block.start);
        let rect = (*laid.box_rects().get(index - first)?)?;
        Some(rect.translate_offset(Offset::new(0.0, block.top)))
    }

    /// Where the last layout put each measured placeholder of the text, in ordinal order, as
    /// [`placeholder_rect`](Self::placeholder_rect) answers for one.
    pub fn placeholder_rects(&self) -> impl Iterator<Item = Option<Rect<f64>>> {
        PlaceholderOrdinal::in_order()
            .take(self.placeholders.len())
            .map(|ordinal| self.placeholder_rect(ordinal))
    }

    // ===== Carets and lines =====

    /// The top-left of the caret before the text at `position`, as
    /// [`TextPainter::offset_for_caret`](crate::TextPainter::offset_for_caret)
    /// gives it.
    #[must_use]
    pub fn offset_for_caret(&self, position: TextPosition) -> Offset<f64> {
        let (block, laid, position) = self.locate(position, "offset_for_caret");
        let caret = laid.layout.caret(position);
        Offset::new(caret.dx, caret.dy + block.top)
    }

    /// The text position nearest `point`: a grapheme boundary on the line under
    /// it, on the first line above the text and the last one below.
    #[must_use]
    pub fn position_for_offset(&self, point: Offset<f64>) -> TextPosition {
        let _ = self.measured("position_for_offset");
        let (block, laid) = self.laid(self.blocks.at(point.dy));
        let within = Offset::new(point.dx, point.dy - block.top);
        let position = laid.layout.position_at(within);
        TextPosition::new(position.offset + block.start, position.affinity)
    }

    /// The text painted on `side` of the caret at `position`, and the line it is on.
    pub(in crate::text_painter) fn beside(&self, position: TextPosition, side: LineSide) -> Beside {
        let (block, laid, position) = self.locate(position, "step_to_side");
        let Beside { line, run } = laid.layout.beside(position, side);
        Beside {
            line: line + block.first_line,
            run: run.map(|run| RunBeside {
                text: run.text.start + block.start..run.text.end + block.start,
                ..run
            }),
        }
    }

    /// As [`painted_edge`](Self::painted_edge).
    pub(in crate::text_painter) fn edge_of(
        &self,
        range: Range<usize>,
        side: LineSide,
    ) -> Option<TextPosition> {
        let _ = self.measured("painted_edge");
        let (block, laid) = self.laid(self.blocks.holding(range.start));
        let within = range.start - block.start..range.end.checked_sub(block.start)?;
        let position = laid.layout.painted_edge(within, side)?;
        Some(TextPosition::new(
            position.offset + block.start,
            position.affinity,
        ))
    }

    /// Where a caret stands at the `side` end of line `line`; `None` for a line that shows no
    /// text.
    pub(in crate::text_painter) fn line_edge(
        &self,
        line: usize,
        side: LineSide,
    ) -> Option<TextPosition> {
        let (block, laid) = self.laid(self.blocks.holding_line(line)?);
        let position = laid.layout.line_edge(line - block.first_line, side)?;
        let position = TextPosition::new(position.offset + block.start, position.affinity);
        Some(position)
    }

    /// The way the paragraph of line `line` reads; `None` where it turns, or has no word.
    pub(in crate::text_painter) fn paragraph_reading(&self, line: usize) -> Option<TextDirection> {
        let (block, laid) = self.laid(self.blocks.holding_line(line)?);
        laid.layout.paragraph_reading(line - block.first_line)
    }

    /// The line the caret at `position` is painted on: at a soft wrap the one
    /// that ends there upstream and the one that starts there downstream.
    #[must_use]
    pub fn line_of(&self, position: TextPosition) -> usize {
        let (block, laid, position) = self.locate(position, "line_of");
        block.first_line + laid.layout.line_of(position)
    }

    /// Where line `line` is and which text it holds, its hard break left out;
    /// `None` past the last one.
    #[must_use]
    pub fn line_bounds(&self, line: usize) -> Option<TextLineBounds> {
        let _ = self.measured("line_bounds");
        let (block, laid) = self.laid(self.blocks.holding_line(line)?);
        let bounds = laid.layout.line_bounds(line - block.first_line)?;
        Some(TextLineBounds {
            top: bounds.top + block.top,
            bottom: bounds.bottom + block.top,
            text: bounds.text.start + block.start..bounds.text.end + block.start,
        })
    }

    /// The lines whose boxes reach into `top..bottom` of the text: what a
    /// viewport over it shows.
    #[must_use]
    pub fn lines_between(&self, top: f64, bottom: f64) -> Range<usize> {
        let _ = self.measured("lines_between");
        let (first, end) = self.blocks.reaching(top, bottom);
        let lines_in = |index: usize| {
            let (block, laid) = self.laid(index);
            let lines = laid
                .layout
                .lines_between(top - block.top, bottom - block.top);
            block.first_line + lines.start..block.first_line + lines.end
        };
        let last = self.blocks.all().len() - 1;
        let first = if first > last {
            self.blocks.all()[last].lines().end
        } else {
            lines_in(first).start
        };
        first
            ..end
                .checked_sub(1)
                .map_or(first, |index| lines_in(index).end.max(first))
    }

    /// The boxes of the text between bytes `start` and `end`: one per stretch of
    /// one direction on one line, in visual order, as tall as its line.
    #[must_use]
    pub fn boxes_for_selection(&self, start: usize, end: usize) -> Vec<TextBox> {
        let _ = self.measured("boxes_for_selection");
        let mut boxes = Vec::new();
        for index in self.blocks.holding(start)..self.blocks.all().len() {
            let (block, laid) = self.laid(index);
            if block.start >= end {
                break;
            }
            let range = TextRange::new(start.saturating_sub(block.start), end - block.start);
            boxes.extend(laid.layout.boxes(range).into_iter().map(|text_box| {
                TextBox::new(
                    text_box.rect.translate_offset(Offset::new(0.0, block.top)),
                    text_box.direction,
                )
            }));
        }
        boxes
    }

    /// The word at `position`, as
    /// [`TextPainter::word_boundary`](crate::TextPainter::word_boundary) gives it.
    /// It is read from the text and needs no layout.
    #[must_use]
    pub fn word_boundary(&self, position: TextPosition) -> TextRange {
        // Read from the text, which words need no layout of, since a word is
        // chosen between the segments on both sides of a cut.
        let (start, end) = word_at(&self.text, position.offset);
        TextRange::new(start, end)
    }

    /// The text's lines by run and grapheme cluster, which a text field describes
    /// to assistive technology: a few lines at a time, in order.
    pub fn line_layouts(&self) -> impl Iterator<Item = LineLayouts<'_>> {
        let _ = self.measured("line_layouts");
        (0..self.blocks.all().len()).map(|index| {
            let (block, laid) = self.laid(index);
            LineLayouts {
                start: block.start,
                top: block.top,
                text: &self.text[block.text()],
                lines: laid.layout.line_layouts(),
                memo: &laid.memo,
            }
        })
    }
}
