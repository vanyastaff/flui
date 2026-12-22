//! The lines a range of the focused field crosses, for the answers AppKit and
//! UIKit want a line at a time: the candidate window's rectangle
//! ([`first_line`]) and the selection's (`selection_rects`).
//!
//! The store's contract is line-agnostic (ADR-0090): it answers a range's
//! bounding rectangle and the caret at an offset, and nothing about lines.
//! The lines come from the carets: a caret whose middle lies below the bottom
//! of a line's first caret sits on a later line. Carets only descend as the
//! offset grows in horizontal text, so a binary search finds where each line
//! ends in O(log n) caret reads, and a line's rectangle is the store's
//! rectangle of its part of the range. A caret at a line break is taken to
//! sit at the start of the later line, as the field's carets do.

use flui_foundation::geometry::Bounds;
use flui_platform::text::store::utf16::{OffsetError, Utf16Offset, Utf16Range};
use flui_platform::text::store::{TextStoreError, TextStoreRead};

/// The rectangle of `range`'s first line, and the part of the range on it: the
/// caret for an empty range. An end that splits a surrogate pair moves out to
/// cover the whole scalar. The store's refusal is returned (`NoLayout` while
/// the field has no layout for it).
pub(super) fn first_line(
    session: &dyn TextStoreRead,
    range: Utf16Range,
) -> Result<(Bounds<f64>, Utf16Range), TextStoreError> {
    let (start, line) = caret(session, range.start(), Toward::Start)?;
    if range.is_empty() {
        return Ok((line, Utf16Range::collapsed(start)));
    }
    let (last, _) = caret(session, range.end(), Toward::End)?;
    let end = line_end(session, start, line, last)?;
    let part = Utf16Range::try_new(start, end).expect("BUG: a line's part ends after it starts");
    Ok((session.rect_for_range(part)?.bounds, part))
}

/// Which way an offset that splits a surrogate pair moves to reach a scalar
/// boundary.
#[derive(Clone, Copy)]
pub(super) enum Toward {
    Start,
    End,
}

/// The caret at `at`, or at the scalar boundary `toward` it when `at` splits
/// a surrogate pair, and the boundary it is at.
pub(super) fn caret(
    session: &dyn TextStoreRead,
    at: Utf16Offset,
    toward: Toward,
) -> Result<(Utf16Offset, Bounds<f64>), TextStoreError> {
    match session.rect_for_range(Utf16Range::collapsed(at)) {
        Ok(rect) => Ok((at, rect.bounds)),
        Err(TextStoreError::Offset(OffsetError::SplitsSurrogatePair(_))) => {
            // An offset inside a pair has a unit on each side of it.
            let at = Utf16Offset::new(match toward {
                Toward::Start => at.get().saturating_sub(1),
                Toward::End => at.get().saturating_add(1),
            });
            Ok((
                at,
                session.rect_for_range(Utf16Range::collapsed(at))?.bounds,
            ))
        }
        Err(error) => Err(error),
    }
}

/// The first offset after `start`, up to `last`, whose caret sits on a later
/// line than `line`, the caret at `start`; `last` when every caret up to it
/// sits on that line. Always past `start`: carets that do not descend with the
/// offset (a store outside the contract) leave no line to step over, and the
/// rest is one line.
pub(super) fn line_end(
    session: &dyn TextStoreRead,
    start: Utf16Offset,
    line: Bounds<f64>,
    last: Utf16Offset,
) -> Result<Utf16Offset, TextStoreError> {
    let later = |bounds: Bounds<f64>| bounds.center().y > line.bottom();
    if !later(caret(session, last, Toward::End)?.1) {
        return Ok(last);
    }
    // The caret at `before` sits on the line, the one at `after` below it.
    // `after` is always a scalar boundary; `before` may lie inside a pair,
    // whose caret is the one at the pair's start.
    let (mut before, mut after) = (start.get(), last.get());
    while after - before > 1 {
        let middle = before + (after - before) / 2;
        let (boundary, bounds) = caret(session, Utf16Offset::new(middle), Toward::Start)?;
        if later(bounds) {
            after = boundary.get();
        } else {
            before = middle;
        }
    }
    Ok(if after > start.get() {
        Utf16Offset::new(after)
    } else {
        last
    })
}

/// A field laid out on lines, for the tests of what is read from its carets.
#[cfg(test)]
pub(super) mod testing {
    use std::cell::Cell;

    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Bounds, Point, Size};
    use flui_platform::text::store::utf16::{self, Utf16Offset, Utf16Range};
    use flui_platform::text::store::{
        Composition, PointMode, RangeRect, Selection, TextStoreError, TextStoreRead,
    };

    /// Each scalar's advance.
    pub(in super::super) const ADVANCE: f64 = 10.0;
    /// Each line's height.
    pub(in super::super) const LINE: f64 = 20.0;
    /// The width a right-to-left line runs from.
    pub(in super::super) const WIDTH: f64 = 100.0;

    /// A document laid out on lines that start at the given UTF-16 offsets,
    /// each running its way, one advance per scalar: the field's geometry as
    /// the store's contract gives it, a caret at a line's start on that line.
    pub(in super::super) struct LaidOutLines {
        text: String,
        lines: Vec<(usize, TextDirection)>,
        /// How many rectangles were asked for.
        pub(in super::super) reads: Cell<usize>,
        /// The field's box: the part of the text it shows.
        visible: Bounds<f64>,
    }

    impl LaidOutLines {
        pub(in super::super) fn new(text: &str, lines: &[(usize, TextDirection)]) -> Self {
            Self {
                text: text.to_owned(),
                lines: lines.to_vec(),
                reads: Cell::new(0),
                visible: Bounds::new(Point::new(0.0, 0.0), Size::new(1000.0, 1000.0)),
            }
        }

        /// This layout in a field whose box shows only `(x, y, width,
        /// height)` of it: the text scrolled under the box.
        pub(in super::super) fn shown_in(
            self,
            (x, y, width, height): (f64, f64, f64, f64),
        ) -> Self {
            Self {
                visible: Bounds::new(Point::new(x, y), Size::new(width, height)),
                ..self
            }
        }

        /// The line `at` sits on, and the scalars between its start and `at`.
        fn place(&self, at: usize) -> (usize, TextDirection, usize) {
            let index = self
                .lines
                .iter()
                .rposition(|&(start, _)| start <= at)
                .expect("a test layout's first line starts at 0");
            let (start, direction) = self.lines[index];
            let prefix = utf16::byte_offset(&self.text, Utf16Offset::new(start))
                .expect("a line starts on a scalar boundary");
            let end = utf16::byte_offset(&self.text, Utf16Offset::new(at))
                .expect("a place is asked for at a scalar boundary");
            (index, direction, self.text[prefix..end].chars().count())
        }

        /// The edge `column` scalars into a line running `direction`.
        fn x(direction: TextDirection, column: usize) -> f64 {
            let advance = column as f64 * ADVANCE;
            match direction {
                TextDirection::Ltr => advance,
                TextDirection::Rtl => WIDTH - advance,
            }
        }

        fn top(line: usize) -> f64 {
            line as f64 * LINE
        }

        fn caret(&self, at: usize) -> Bounds<f64> {
            let (line, direction, column) = self.place(at);
            Bounds::new(
                Point::new(Self::x(direction, column), Self::top(line)),
                Size::new(0.0, LINE),
            )
        }

        /// The box of the scalar that starts at `at`.
        fn scalar_box(&self, at: usize) -> Bounds<f64> {
            let (line, direction, column) = self.place(at);
            let (a, b) = (Self::x(direction, column), Self::x(direction, column + 1));
            Bounds::from_corners(
                Point::new(a.min(b), Self::top(line)),
                Point::new(a.max(b), Self::top(line) + LINE),
            )
        }
    }

    impl TextStoreRead for LaidOutLines {
        fn document_len(&self) -> Utf16Offset {
            utf16::utf16_len(&self.text)
        }

        fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
            Ok(self.text[utf16::byte_range(&self.text, range)?].to_owned())
        }

        fn selection(&self) -> Selection {
            Selection::collapsed(Utf16Offset::ZERO)
        }

        fn composition(&self) -> Option<Composition> {
            None
        }

        /// The union of the range's scalar boxes, the caret for an empty one.
        fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
            self.reads.set(self.reads.get() + 1);
            let bytes = utf16::byte_range(&self.text, range)?;
            let bounds = if range.is_empty() {
                self.caret(range.start().get())
            } else {
                self.text[bytes.clone()]
                    .char_indices()
                    .map(|(byte, _)| {
                        let at = utf16::utf16_offset(&self.text, bytes.start + byte)
                            .expect("a scalar starts on a boundary");
                        self.scalar_box(at.get())
                    })
                    .reduce(|union, scalar| union.union(&scalar))
                    .expect("a non-empty range holds a scalar")
            };
            Ok(RangeRect {
                bounds,
                clipped: false,
            })
        }

        fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
            Ok(self.visible)
        }

        fn index_at_point(
            &self,
            _point: Point<f64>,
            _mode: PointMode,
        ) -> Result<Utf16Offset, TextStoreError> {
            Err(TextStoreError::NoLayout)
        }

        fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
            Ok(Some(self.visible))
        }
    }

    pub(in super::super) fn span(start: usize, end: usize) -> Utf16Range {
        Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end))
            .expect("a test span starts first")
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Bounds, Point, Size};

    use super::first_line;
    use super::testing::{LINE, LaidOutLines, span};

    /// The candidate window stands by the first line of what is composed, not
    /// by the box around every line of it.
    #[test]
    fn a_range_is_answered_by_its_first_line_and_the_part_on_it() {
        use TextDirection::{Ltr, Rtl};
        let rect =
            |x: f64, y: f64, width: f64| Bounds::new(Point::new(x, y), Size::new(width, LINE));
        let three = || LaidOutLines::new("one two three", &[(0, Ltr), (4, Ltr), (8, Ltr)]);
        let rows = [
            (
                "one line",
                three(),
                span(4, 6),
                rect(0.0, LINE, 20.0),
                span(4, 6),
            ),
            (
                "two lines",
                three(),
                span(2, 6),
                rect(20.0, 0.0, 20.0),
                span(2, 4),
            ),
            (
                "three lines",
                three(),
                span(1, 13),
                rect(10.0, 0.0, 30.0),
                span(1, 4),
            ),
            (
                "from the start of a line into the next",
                three(),
                span(4, 9),
                rect(0.0, LINE, 40.0),
                span(4, 8),
            ),
            (
                "a caret",
                three(),
                span(8, 8),
                rect(0.0, 2.0 * LINE, 0.0),
                span(8, 8),
            ),
            (
                "a right-to-left first line",
                LaidOutLines::new("abc def", &[(0, Rtl), (4, Ltr)]),
                span(1, 6),
                rect(60.0, 0.0, 30.0),
                span(1, 4),
            ),
            (
                "a line that ends in an emoji",
                LaidOutLines::new("a😀b", &[(0, Ltr), (3, Ltr)]),
                span(1, 4),
                rect(10.0, 0.0, 10.0),
                span(1, 3),
            ),
        ];
        for (case, layout, range, bounds, part) in rows {
            assert_eq!(first_line(&layout, range), Ok((bounds, part)), "{case}");
        }
    }

    /// AppKit asks as the user types, so the answer does not grow with the
    /// document: four rectangles where the range is on one line, and a binary
    /// search more where it wraps.
    #[test]
    fn the_first_line_is_found_in_a_few_reads() {
        use TextDirection::Ltr;
        let text = "a".repeat(10_000);
        let lines: Vec<_> = (0..100).map(|line| (line * 100, Ltr)).collect();
        for (case, range, part, reads) in [
            ("one line", span(150, 180), span(150, 180), 4),
            ("a hundred lines", span(50, 10_000), span(50, 100), 4 + 14),
        ] {
            let layout = LaidOutLines::new(&text, &lines);
            let (_, found) = first_line(&layout, range).expect("the layout answers");
            assert_eq!(found, part, "{case}");
            assert!(
                layout.reads.get() <= reads,
                "{case}: {} reads",
                layout.reads.get()
            );
        }
    }
}
