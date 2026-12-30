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
    fn line_edge(&self, line: usize, side: LineSide) -> Option<TextPosition>;
    fn bounds(&self, line: usize) -> Option<TextLineBounds>;
    /// The way the paragraph of `line` reads, where it does not turn.
    fn reading(&self, line: usize) -> Option<TextDirection>;

    /// Where a caret at `from` goes to `side`. `unit` answers how far: the place in the text one
    /// unit on from a byte, or one back.
    fn step(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        let Beside { line, run } = self.beside(from, side);
        // Whether text of the paragraph's own direction goes on that way.
        let base = self.reading(line).unwrap_or_else(|| self.direction());
        let onward = (side == LineSide::Right) == (base == TextDirection::Ltr);
        let Some(bounds) = self.bounds(line) else {
            return from;
        };
        let Some(RunBeside { text, direction }) = run else {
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
            return self.settle(line, &bounds, unit(self.text(), edge, onward), side, base);
        };
        let forward = onward == (direction == base);
        let to = if forward {
            unit(self.text(), text.start, true)
        } else {
            unit(self.text(), text.end, false)
        };
        // The paragraph's own text at the end of the line goes on past it.
        let is_last = if onward {
            text.end == bounds.text.end
        } else {
            text.start == bounds.text.start
        };
        if is_last && direction == base {
            return self.settle(line, &bounds, to, side, base);
        }
        // The far side of what the step went over, which at the stretch's end is painted apart
        // from the text that follows.
        if forward && to >= text.end {
            TextPosition::upstream(text.end)
        } else {
            TextPosition::downstream(to.max(text.start))
        }
    }

    /// A caret at byte `to` of the text, where a step from `line` to `side` over text of `base` took
    /// it. On the line that way it stands at the near end first, where that shows other text than
    /// the line starts or ends with.
    fn settle(
        &self,
        line: usize,
        bounds: &TextLineBounds,
        to: usize,
        side: LineSide,
        base: TextDirection,
    ) -> TextPosition {
        let onward = (side == LineSide::Right) == (base == TextDirection::Ltr);
        let near = match side {
            LineSide::Left => LineSide::Right,
            LineSide::Right => LineSide::Left,
        };
        let turned = next_line(line, onward).and_then(|next| {
            let there = self.bounds(next)?;
            let left = if onward {
                to >= there.text.start
            } else {
                to < bounds.text.start
            };
            let entry = if onward {
                there.text.start
            } else {
                there.text.end
            };
            let edge = self.line_edge(next, near)?;
            (left && edge.offset != entry).then_some(edge)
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

    fn line_edge(&self, line: usize, side: LineSide) -> Option<TextPosition> {
        self.0.laid_out("step_to_side").layout.line_edge(line, side)
    }

    fn bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.0.line_bounds(line)
    }

    fn reading(&self, line: usize) -> Option<TextDirection> {
        self.0
            .laid_out("reading_direction")
            .layout
            .paragraph_reading(line)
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

    fn line_edge(&self, line: usize, side: LineSide) -> Option<TextPosition> {
        self.0.line_edge(line, side)
    }

    fn bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.0.line_bounds(line)
    }

    fn reading(&self, line: usize) -> Option<TextDirection> {
        self.0.paragraph_reading(line)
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

    /// The way the paragraph of a caret at `position` reads: that of its words, where they all read one
    /// way, and the text's own where they turn or there are none.
    ///
    /// It says which side of the line is on in the text for a key that names a side and moves by
    /// the text: English in a field of a right-to-left application goes on to the right.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn reading_direction(&self, position: TextPosition) -> TextDirection {
        let lines = Paragraph(self);
        lines
            .reading(self.line_of(position))
            .unwrap_or_else(|| lines.direction())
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

    /// The way the paragraph of a caret at `position` reads, as [`TextPainter::reading_direction`]
    /// answers.
    ///
    /// # Panics
    ///
    /// Panics without a [layout](Self::has_layout).
    #[must_use]
    pub fn reading_direction(&self, position: TextPosition) -> TextDirection {
        self.paragraph_reading(self.line_of(position))
            .unwrap_or_else(|| self.text_direction())
    }
}
