//! A caret's step to a side of the screen, through text that turns.
//!
//! A line holds stretches of both directions, and going to one side is going on in the text over
//! one of them and back over the next (UAX #9). So a step asks which stretch is painted beside the
//! caret, takes its place in the text from there, and stops where the stretch ends: the text goes
//! on elsewhere on the line.

use flui_foundation::TextDirection;

use super::{LongTextPainter, TextPainter};
use crate::parley_text::{Beside, RunBeside};
use crate::typography::{LineSide, TextLineBounds, TextPosition};

/// What a step reads of the lines of a laid out text.
trait Lines {
    fn text(&self) -> &str;
    /// The direction the lines start from.
    fn direction(&self) -> TextDirection;
    fn beside(&self, position: TextPosition, side: LineSide) -> Beside;
    fn line_edge(&self, line: usize, side: LineSide) -> Option<(TextPosition, TextDirection)>;
    fn bounds(&self, line: usize) -> Option<TextLineBounds>;

    /// Where a caret at `from` goes to `side`. `unit` answers how far: the place in the text one
    /// unit on from a byte, or one back.
    fn step(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        let base = self.direction();
        // Whether text of the lines' own direction goes on that way.
        let onward = (side == LineSide::Right) == (base == TextDirection::Ltr);
        let Beside { line, run } = self.beside(from, side);
        let Some(bounds) = self.bounds(line) else {
            return from;
        };
        let Some(RunBeside {
            text,
            direction,
            ends_line,
        }) = run
        else {
            // At the last end of the text there is nowhere to go, though the text may start or end
            // elsewhere on the line.
            if next_line(line, onward)
                .and_then(|next| self.bounds(next))
                .is_none()
            {
                return from;
            }
            let edge = if onward {
                bounds.text.end
            } else {
                bounds.text.start
            };
            return self.settle(line, &bounds, unit(self.text(), edge, onward), onward);
        };
        let forward = onward == (direction == base);
        let to = if forward {
            unit(self.text(), text.start, true)
        } else {
            unit(self.text(), text.end, false)
        };
        if ends_line && direction == base {
            return self.settle(line, &bounds, to, onward);
        }
        // The far side of what the step went over, which at the stretch's end is painted apart
        // from the text that follows.
        if forward && to >= text.end {
            TextPosition::upstream(text.end)
        } else {
            TextPosition::downstream(to.max(text.start))
        }
    }

    /// A caret at byte `to` of the text, where a step that goes `onward` or back from `line` took
    /// it. On the line that way it stands at the near end first, where that shows text against
    /// the lines' direction: `to` is at the far side of that text.
    fn settle(
        &self,
        line: usize,
        bounds: &TextLineBounds,
        to: usize,
        onward: bool,
    ) -> TextPosition {
        let base = self.direction();
        let near = if onward == (base == TextDirection::Ltr) {
            LineSide::Left
        } else {
            LineSide::Right
        };
        let turned = next_line(line, onward).and_then(|next| {
            let there = self.bounds(next)?;
            let left = if onward {
                to >= there.text.start
            } else {
                to < bounds.text.start
            };
            let (edge, direction) = self.line_edge(next, near)?;
            (left && direction != base).then_some(edge)
        });
        turned.unwrap_or(TextPosition::downstream(to))
    }
}

/// The line after `line` in the text, or the one before it.
fn next_line(line: usize, onward: bool) -> Option<usize> {
    if onward {
        line.checked_add(1)
    } else {
        line.checked_sub(1)
    }
}

struct Paragraph<'a>(&'a TextPainter);

impl Lines for Paragraph<'_> {
    fn text(&self) -> &str {
        self.0.laid_out("step_to_side").layout.text()
    }

    fn direction(&self) -> TextDirection {
        self.0.text_direction().unwrap_or(TextDirection::Ltr)
    }

    fn beside(&self, position: TextPosition, side: LineSide) -> Beside {
        self.0
            .laid_out("step_to_side")
            .layout
            .beside(position, side)
    }

    fn line_edge(&self, line: usize, side: LineSide) -> Option<(TextPosition, TextDirection)> {
        self.0.laid_out("step_to_side").layout.line_edge(line, side)
    }

    fn bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.0.line_bounds(line)
    }
}

struct Blocks<'a>(&'a LongTextPainter);

impl Lines for Blocks<'_> {
    fn text(&self) -> &str {
        self.0.text()
    }

    fn direction(&self) -> TextDirection {
        self.0.text_direction()
    }

    fn beside(&self, position: TextPosition, side: LineSide) -> Beside {
        self.0.beside(position, side)
    }

    fn line_edge(&self, line: usize, side: LineSide) -> Option<(TextPosition, TextDirection)> {
        self.0.line_edge(line, side)
    }

    fn bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.0.line_bounds(line)
    }
}

impl TextPainter {
    /// Where a caret painted at `from` goes one step to `side` of the screen: over the text shown
    /// there, which is on in the text or back in it by the direction of that text.
    ///
    /// `unit` says how long a step is: given the text, a byte and whether to go on or back, it
    /// answers the byte one unit that way, as [`next_grapheme_boundary`] and
    /// [`previous_word_start`] do. A step ends at the latest where the text turns. The affinity of
    /// the answer keeps the caret on the side of the text it came over.
    ///
    /// Past the end of a line the step goes to the next line in the text, or the one before.
    ///
    /// [`next_grapheme_boundary`]: crate::text_boundaries::next_grapheme_boundary
    /// [`previous_word_start`]: crate::text_boundaries::previous_word_start
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn step_to_side(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        Paragraph(self).step(from, side, unit)
    }
}

impl LongTextPainter {
    /// Where a caret painted at `from` goes one step to `side` of the screen, as
    /// [`TextPainter::step_to_side`] answers.
    ///
    /// # Panics
    ///
    /// Panics without a [layout](Self::has_layout).
    #[must_use]
    pub fn step_to_side(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        Blocks(self).step(from, side, unit)
    }
}
