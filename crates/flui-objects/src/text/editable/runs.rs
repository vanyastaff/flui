//! The field's text as blocks of runs for assistive technology, built by the
//! shared [`text_block`], with the selection.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_painting::LinesMemo;
use flui_painting::typography::TextPosition;
use flui_semantics::{TextBlock, TextContent, TextRunError, TextRunSelection};

use super::RenderEditable;
use super::field_text::LaidLines;
use crate::text::runs::text_block;

/// What is kept with the lines of a block that an edit elsewhere leaves alone.
struct Described {
    /// The width and the height of the caret, which an empty line's run is as large as.
    caret: (f64, Option<f64>),
    block: TextBlock,
}

impl RenderEditable {
    /// The laid-out text as runs, with the selection, or `None` before
    /// layout. A run the semantics model refuses is a bug in this
    /// description: it is logged and the field publishes its value alone.
    pub(super) fn semantics_text_content(&self) -> Option<TextContent> {
        if !self.text.has_layout() {
            return None;
        }
        match self.describe_runs() {
            Ok(content) => Some(content),
            Err(error) => {
                tracing::error!(%error, "BUG: a text field's layout described a run the semantics model refuses");
                None
            }
        }
    }

    fn describe_runs(&self) -> Result<TextContent, TextRunError> {
        let mut blocks = Vec::new();
        for laid in self.text.laid_lines() {
            let offset = Offset::new(0.0, laid.top) - self.scroll();
            let block = self.describe_lines(&laid)?;
            blocks.push(block.at(laid.start, laid.first_line, offset));
        }
        let content = TextContent::of_blocks(blocks)?;
        match self.run_selection(&content) {
            Some(selection) => content.with_selection(selection),
            None => Ok(content),
        }
    }

    /// The runs of `laid`, the ones they were described by last time where neither the lines nor
    /// the caret has changed.
    fn describe_lines(&self, laid: &LaidLines<'_>) -> Result<TextBlock, TextRunError> {
        let caret = (self.caret_width, self.caret_height);
        if let Some(kept) = laid.memo.and_then(LinesMemo::get::<Described>)
            && kept.caret == caret
        {
            return Ok(kept.block.clone());
        }
        let block = text_block(
            laid.text,
            laid.lines,
            self.text.text_direction(),
            |start, _| {
                let at = TextPosition::downstream(laid.start + start);
                let (at, line_height) = self.caret_in_text(at);
                Rect::from_origin_size(
                    Point::new(at.dx, at.dy - laid.top),
                    Size::new(self.caret_width, self.caret_height.unwrap_or(line_height)),
                )
            },
            &[],
        )?;
        if let Some(memo) = laid.memo {
            let block = block.clone();
            memo.keep(Arc::new(Described { caret, block }));
        }
        Ok(block)
    }

    /// The selection, focus at the caret, as positions in `content`: `None`
    /// when an end falls inside a published character, which the
    /// controller's grapheme snapping rules out.
    fn run_selection(&self, content: &TextContent) -> Option<TextRunSelection> {
        let caret = self.caret_byte_offset;
        let anchor = match &self.selection {
            Some(range) if range.end == caret => range.start,
            Some(range) => range.end,
            None => caret,
        };
        Some(TextRunSelection::new(
            content.position_at(anchor)?,
            content.position_at(caret)?,
        ))
    }
}
