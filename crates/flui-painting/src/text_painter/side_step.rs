//! A caret's step to a side of the screen, through text that turns.
//!
//! A line holds stretches of both directions, and going to one side is going on in the text over
//! one of them and back over the next (UAX #9). So a step asks which stretch is painted beside the
//! caret, takes its place in the text from there, and stops where the stretch ends: the text goes
//! on elsewhere on the line.

use std::ops::Range;

use flui_foundation::TextDirection;

use super::{LaidOutText, LongTextPainter, TextPainter};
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
    /// The line a caret at `position` is painted on.
    fn line_of(&self, position: TextPosition) -> usize;

    /// The way the lines of the text follow each other: as its first paragraph with a letter reads.
    ///
    /// It is one for the whole text. By the reading of each paragraph a step to one side would go
    /// down out of one and back up out of the next, and never pass them.
    fn order(&self) -> TextDirection {
        self.text()
            .find(char::is_alphabetic)
            .and_then(|first| self.reading(self.line_of(TextPosition::downstream(first))))
            .unwrap_or_else(|| self.direction())
    }

    /// Where a caret at `from` goes to `side`. `unit` answers how far: the place in the text one
    /// unit on from a byte, or one back.
    fn step(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        let Beside { line, run } = self.beside(from, side);
        let base = self.order();
        let way = Way { side, base };
        let Some(bounds) = self.bounds(line) else {
            return from;
        };
        if let Some(run) = &run {
            let to = if way.goes_on(run.direction) {
                unit(self.text(), run.text.start, true)
            } else {
                unit(self.text(), run.text.end, false)
            };
            return self.reach(way, line, bounds, run, to);
        }
        // At the last end of the text there is nowhere to go, though the text may start or end
        // elsewhere on the line.
        let next = way.next_line(line);
        let Some(there) = next.and_then(|next| self.bounds(next)) else {
            return from;
        };
        let next = next.unwrap_or(line);
        let edge = if way.onward() {
            bounds.text.end
        } else {
            bounds.text.start
        };
        let near = self.near_edge(way, next, &there);
        // The end of a line that wraps is the place the line after it starts at, so a step back goes
        // on past it.
        let is_wrap = !way.onward() && near.offset == edge;
        if from.offset == edge || is_wrap {
            self.enter(way, next, there, unit(self.text(), edge, way.onward()))
        } else {
            // The text of the line ends elsewhere on it, so none of the next line is passed yet.
            near
        }
    }

    /// The caret a step that goes over `run` of `line` to byte `to` leaves: there, or where the
    /// run ends first.
    fn reach(
        &self,
        way: Way,
        line: usize,
        bounds: TextLineBounds,
        run: &RunBeside,
        to: usize,
    ) -> TextPosition {
        // A step passes the end of a line only from the run that is last in the text and on the
        // screen both.
        let is_last = run.ends_line
            && if way.onward() {
                run.text.end == bounds.text.end
            } else {
                run.text.start == bounds.text.start
            };
        if is_last
            && let Some(next) = way.next_line(line)
            && let Some(there) = self.bounds(next)
        {
            let leaves = if way.onward() {
                to >= there.text.start
            } else {
                to < bounds.text.start
            };
            if leaves {
                return self.enter(way, next, there, to);
            }
        }
        // The far side of what the step went over: at the run's end the text that follows is
        // painted apart.
        if way.goes_on(run.direction) && to >= run.text.end {
            TextPosition::upstream(run.text.end)
        } else {
            TextPosition::downstream(to.max(run.text.start))
        }
    }

    /// The caret a step to byte `to` leaves when it comes to `line`, or passes it.
    ///
    /// It stands at the near end of the line first where that shows other text than the line starts
    /// or ends with, and goes no further than the text there does.
    fn enter(
        &self,
        way: Way,
        mut line: usize,
        mut bounds: TextLineBounds,
        to: usize,
    ) -> TextPosition {
        loop {
            let edge = self.near_edge(way, line, &bounds);
            let (entry, past) = if way.onward() {
                (bounds.text.start, to > bounds.text.start)
            } else {
                (bounds.text.end, to < bounds.text.end)
            };
            if edge.offset != entry || !past {
                return edge;
            }
            let run = self.beside(edge, way.side).run;
            let next = way.next_line(line);
            let next = next.and_then(|next| Some((next, self.bounds(next)?)));
            let passes = next.as_ref().is_some_and(|(_, there)| {
                if way.onward() {
                    to >= there.text.start
                } else {
                    to < bounds.text.start
                }
            });
            let turns = run
                .as_ref()
                .is_some_and(|run| !(run.ends_line && run.direction == way.base));
            match (run, next) {
                (_, Some((next, there))) if passes && !turns => (line, bounds) = (next, there),
                (Some(run), _) => return self.reach(way, line, bounds, &run, to),
                (None, _) => return TextPosition::downstream(to),
            }
        }
    }

    /// Where a caret that goes `way` comes to `line`.
    fn near_edge(&self, way: Way, line: usize, bounds: &TextLineBounds) -> TextPosition {
        let near = match way.side {
            LineSide::Left => LineSide::Right,
            LineSide::Right => LineSide::Left,
        };
        self.line_edge(line, near).unwrap_or_else(|| {
            TextPosition::downstream(if way.onward() {
                bounds.text.start
            } else {
                bounds.text.end
            })
        })
    }
}

/// The side a step goes to, in a text whose lines follow each other in `base`.
#[derive(Clone, Copy)]
struct Way {
    side: LineSide,
    base: TextDirection,
}

impl Way {
    /// Whether text of `direction` goes on that way, or back.
    fn goes_on(self, direction: TextDirection) -> bool {
        (self.side == LineSide::Right) == (direction == TextDirection::Ltr)
    }

    /// Whether the lines do.
    fn onward(self) -> bool {
        self.goes_on(self.base)
    }

    /// The line after `line` in the text, or the one before it.
    fn next_line(self, line: usize) -> Option<usize> {
        if self.onward() {
            line.checked_add(1)
        } else {
            line.checked_sub(1)
        }
    }
}

pub(super) struct Paragraph<'a>(pub(super) LaidOutText<'a>);

impl Paragraph<'_> {
    pub(super) fn step_caret(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        self.step(from, side, unit)
    }

    pub(super) fn reading_at(&self, line: usize) -> TextDirection {
        self.reading(line).unwrap_or_else(|| self.direction())
    }
}

impl Lines for Paragraph<'_> {
    fn text(&self) -> &str {
        self.0.cache.layout.text()
    }

    fn direction(&self) -> TextDirection {
        self.0
            .painter
            .text_direction()
            .unwrap_or(TextDirection::Ltr)
    }

    fn beside(&self, position: TextPosition, side: LineSide) -> Beside {
        self.0.cache.layout.beside(position, side)
    }

    fn line_edge(&self, line: usize, side: LineSide) -> Option<TextPosition> {
        self.0.cache.layout.line_edge(line, side)
    }

    fn bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.0.line_bounds(line)
    }

    fn line_of(&self, position: TextPosition) -> usize {
        self.0.line_of(position)
    }

    fn reading(&self, line: usize) -> Option<TextDirection> {
        self.0.cache.layout.paragraph_reading(line)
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

    fn line_of(&self, position: TextPosition) -> usize {
        self.0.line_of(position)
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
    /// Past the end of a line the step goes to the next line in the text, or the one before: next to
    /// the right where the first paragraph with a letter reads left to right, and to the left where
    /// it reads the other way. One that turns, or none, leaves it to the direction of the text.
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
        self.expect_laid_out("step_to_side")
            .step_to_side(from, side, unit)
    }

    /// Where a caret stands at the `side` end of what is painted of `range`; `None` for a range over
    /// several lines, over a line break or over nothing painted.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        self.expect_laid_out("painted_edge")
            .painted_edge(range, side)
    }

    /// The way the paragraph of a caret at `position` reads: that of its words and numbers, where all
    /// read one way, and the text's own where they turn or there are none.
    ///
    /// It says which side of the line is on in the text for a key that names a side and moves by
    /// the text: English in a field of a right-to-left application goes on to the right.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn reading_direction(&self, position: TextPosition) -> TextDirection {
        self.expect_laid_out("reading_direction")
            .reading_direction(position)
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

    /// Where a caret stands at the `side` end of what is painted of `range`; `None` for a range over
    /// several lines, over a line break or over nothing painted.
    ///
    /// # Panics
    ///
    /// Panics without a [layout](Self::has_layout).
    #[must_use]
    pub fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        self.edge_of(range, side)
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
