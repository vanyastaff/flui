//! The rectangles UIKit draws a range's selection with and places its
//! handles by (`selectionRectsForRange:`): one per line the range crosses,
//! each with the way its line's text runs and whether it holds the range's
//! start or its end. Pure, over the field's read session, so it runs on every
//! host; the iOS responder hands UIKit what it answers. The lines are the ones
//! [`lines`](super::lines) finds from the field's carets.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Bounds, Point, Size};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{PressTarget, TextStoreError, TextStoreRead};

use super::lines::{Toward, caret, line_end};

/// The most rectangles one answer holds: the lines from the last one on are
/// covered by the last rectangle, so one UIKit query reads a bounded number
/// of carets however many lines the range crosses.
pub(crate) const MAX_LINES: usize = 256;

/// One line's part of a range, as UIKit's `UITextSelectionRect` describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SelectionRect {
    /// The line's part of the range, in window-root logical pixels; for an
    /// empty range, the caret.
    pub(crate) bounds: Bounds<f64>,
    /// The way text runs from the range's first scalar on the line: UIKit
    /// puts the start handle on that side of the rectangle that holds the
    /// start, and the end handle on the other side of the one that holds the
    /// end.
    pub(crate) direction: TextDirection,
    /// Whether the line holds the range's start.
    pub(crate) contains_start: bool,
    /// Whether the line holds the range's end.
    pub(crate) contains_end: bool,
}

impl SelectionRect {
    /// The edges UIKit stands the selection's handles on, as zero-wide
    /// rectangles as tall as their lines: the leading edge of the rectangle
    /// that holds the start and the trailing edge of the one that holds the
    /// end, leading being left for left-to-right text and right for
    /// right-to-left.
    pub(crate) fn handle_edges(rects: &[Self]) -> impl Iterator<Item = Bounds<f64>> + '_ {
        let edge = |rect: &Self, leading: bool| {
            let left = (rect.direction == TextDirection::Ltr) == leading;
            let x = if left {
                rect.bounds.left()
            } else {
                rect.bounds.right()
            };
            Bounds::new(
                Point::new(x, rect.bounds.top()),
                Size::new(0.0, rect.bounds.size.height),
            )
        };
        let start = rects.iter().find(|rect| rect.contains_start);
        let end = rects.iter().rev().find(|rect| rect.contains_end);
        start
            .map(|rect| edge(rect, true))
            .into_iter()
            .chain(end.map(|rect| edge(rect, false)))
    }
}

/// The rectangles of `range`, an offset range inside `session`'s document,
/// one per line in document order, cut to the part of the field the window
/// shows ([`TextStoreRead::visible_bounds`], ancestor clips included): one
/// zero-wide rectangle, the caret, for an empty range, and none when none of
/// it is shown or the store answers a rectangle that is not finite. A line
/// scrolled wholly out of view has none, and a line the cut moves at the
/// range's start or end no longer holds that end ([`clip_to`]). An end that
/// splits a surrogate pair moves out to cover the whole scalar. The store's
/// refusal is returned (`NoLayout` while the field has no layout for it).
pub(crate) fn selection_rects(
    session: &dyn TextStoreRead,
    range: Utf16Range,
) -> Result<Vec<SelectionRect>, TextStoreError> {
    let rects = lines(session, range)?;
    let Some(visible) = session.visible_bounds()? else {
        return Ok(Vec::new());
    };
    if is_finite(visible) && rects.iter().all(|rect| is_finite(rect.bounds)) {
        Ok(clip_to(rects, visible))
    } else {
        tracing::debug!("the field answered a selection rectangle that is not finite");
        Ok(Vec::new())
    }
}

/// `rects` cut to `visible`, the part of the field the window shows. A
/// rectangle the cut leaves nothing of goes (a caret, zero-wide, stays while
/// it stands inside). A
/// line whose edge at the range's start (its leading edge) or end (its
/// trailing edge) the cut moved no longer holds that end: the end is
/// scrolled out, and a handle there would stand at the box's edge instead
/// of at the text.
pub(crate) fn clip_to(rects: Vec<SelectionRect>, visible: Bounds<f64>) -> Vec<SelectionRect> {
    rects
        .into_iter()
        .filter_map(|rect| {
            let bounds = clip_bounds(rect.bounds, visible)?;
            let (leading_cut, trailing_cut) = {
                let left_cut = bounds.left() > rect.bounds.left();
                let right_cut = bounds.right() < rect.bounds.right();
                match rect.direction {
                    TextDirection::Ltr => (left_cut, right_cut),
                    TextDirection::Rtl => (right_cut, left_cut),
                }
            };
            Some(SelectionRect {
                bounds,
                contains_start: rect.contains_start && !leading_cut,
                contains_end: rect.contains_end && !trailing_cut,
                ..rect
            })
        })
        .collect()
}

/// What of `bounds` lies inside `visible`; `None` when nothing does. A
/// zero-wide rectangle (a caret) is kept while it stands inside or on the
/// box's edge.
pub(crate) fn clip_bounds(bounds: Bounds<f64>, visible: Bounds<f64>) -> Option<Bounds<f64>> {
    let left = bounds.left().max(visible.left());
    let right = bounds.right().min(visible.right());
    let top = bounds.top().max(visible.top());
    let bottom = bounds.bottom().min(visible.bottom());
    let caret = bounds.size.width <= 0.0;
    let wide_enough = if caret { right >= left } else { right > left };
    (wide_enough && bottom > top)
        .then(|| Bounds::new(Point::new(left, top), Size::new(right - left, bottom - top)))
}

/// The caret at `at` (`caretRectForPosition:`), clamped to the document and
/// held inside the part of the field the window shows: one standing inside
/// or on its edge is answered as it is, one scrolled out is moved to the
/// nearest edge of the shown part. UIKit documents no value for "no caret"
/// (`caretRectForPosition:` returns "a rectangle that defines the area for
/// drawing a caret"), so a caret is always answered where the field shows
/// something. `None` when the field shows nothing or answers geometry that
/// is not finite; the store's refusal is returned (`NoLayout` while the
/// field has no layout).
pub(crate) fn caret_in(
    session: &dyn TextStoreRead,
    at: Utf16Offset,
) -> Result<Option<Bounds<f64>>, TextStoreError> {
    let at = at.min(session.document_len());
    let (_, caret) = caret(session, at, Toward::Start)?;
    let Some(visible) = session.visible_bounds()? else {
        return Ok(None);
    };
    if !is_finite(caret) || !is_finite(visible) {
        return Ok(None);
    }
    let x = caret.left().clamp(visible.left(), visible.right());
    let top = caret.top().clamp(visible.top(), visible.bottom());
    let bottom = caret.bottom().clamp(visible.top(), visible.bottom());
    Ok(Some(Bounds::new(
        Point::new(x, top),
        Size::new(caret.size.width.min(visible.right() - x), bottom - top),
    )))
}

/// Whether the platform's selection gestures begin at `point`: on the field,
/// or where nothing else takes a press (`target`) within `reach` of the edge
/// a shown selection handle stands on, whose knob the platform draws past the
/// line. A control there, over the field or beside it, keeps its press.
pub(crate) fn gesture_begins(
    target: PressTarget,
    point: Point<f64>,
    rects: &[SelectionRect],
    reach: f64,
) -> bool {
    match target {
        PressTarget::Field => true,
        PressTarget::Other => false,
        PressTarget::Nothing => {
            SelectionRect::handle_edges(rects).any(|edge| edge.dilate(reach).contains(&point))
        }
    }
}

fn lines(
    session: &dyn TextStoreRead,
    range: Utf16Range,
) -> Result<Vec<SelectionRect>, TextStoreError> {
    if range.is_empty() {
        let (at, bounds) = caret(session, range.start(), Toward::Start)?;
        let direction = if at < session.document_len() {
            scalar_direction(session, at, scalar_end(session, at)?)?
        } else if let Some(before) = at.get().checked_sub(1) {
            let (start, _) = caret(session, Utf16Offset::new(before), Toward::Start)?;
            scalar_direction(session, start, at)?
        } else {
            TextDirection::Ltr
        };
        return Ok(vec![SelectionRect {
            bounds,
            direction,
            contains_start: true,
            contains_end: true,
        }]);
    }
    let (first, _) = caret(session, range.start(), Toward::Start)?;
    let (last, _) = caret(session, range.end(), Toward::End)?;
    let mut rects = Vec::new();
    let mut start = first;
    loop {
        let (_, line) = caret(session, start, Toward::Start)?;
        let end = if rects.len() + 1 == MAX_LINES {
            last
        } else {
            line_end(session, start, line, last)?
        };
        let part =
            Utf16Range::try_new(start, end).expect("BUG: a line's part ends after it starts");
        rects.push(SelectionRect {
            bounds: session.rect_for_range(part)?.bounds,
            direction: scalar_direction(session, start, scalar_end(session, start)?)?,
            contains_start: start == first,
            contains_end: end == last,
        });
        if end == last {
            return Ok(rects);
        }
        start = end;
    }
}

/// The end of the scalar that starts at `at`, a boundary before the
/// document's end.
fn scalar_end(session: &dyn TextStoreRead, at: Utf16Offset) -> Result<Utf16Offset, TextStoreError> {
    let (end, _) = caret(
        session,
        Utf16Offset::new(at.get().saturating_add(1)),
        Toward::End,
    )?;
    Ok(end)
}

/// Which way text runs from the scalar `start..end`: right to left when the
/// caret at its start sits right of the middle of its box.
fn scalar_direction(
    session: &dyn TextStoreRead,
    start: Utf16Offset,
    end: Utf16Offset,
) -> Result<TextDirection, TextStoreError> {
    let scalar = Utf16Range::try_new(start, end).expect("BUG: a scalar ends after it starts");
    let (_, start_caret) = caret(session, start, Toward::Start)?;
    let scalar = session.rect_for_range(scalar)?.bounds;
    Ok(if start_caret.center().x > scalar.center().x {
        TextDirection::Rtl
    } else {
        TextDirection::Ltr
    })
}

fn is_finite(bounds: Bounds<f64>) -> bool {
    [
        bounds.origin.x,
        bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
    ]
    .iter()
    .all(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Bounds, Point, Size};
    use flui_platform::text::store::PressTarget;
    use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};

    use super::super::lines::testing::{LINE, LaidOutLines, WIDTH, span};
    use super::{SelectionRect, caret_in, gesture_begins, selection_rects};

    fn rect(
        (x, y, width): (f64, f64, f64),
        direction: TextDirection,
        contains_start: bool,
        contains_end: bool,
    ) -> SelectionRect {
        SelectionRect {
            bounds: Bounds::new(Point::new(x, y), Size::new(width, LINE)),
            direction,
            contains_start,
            contains_end,
        }
    }

    #[test]
    fn a_range_gets_a_rectangle_for_each_line_it_crosses() {
        use TextDirection::{Ltr, Rtl};
        let rows: [(&str, LaidOutLines, Utf16Range, Vec<SelectionRect>); 10] = [
            (
                "one line",
                LaidOutLines::new("hello world", &[(0, Ltr)]),
                span(6, 11),
                vec![rect((60.0, 0.0, 50.0), Ltr, true, true)],
            ),
            (
                "three lines, the middle one whole",
                LaidOutLines::new("one two three", &[(0, Ltr), (4, Ltr), (8, Ltr)]),
                span(2, 10),
                vec![
                    rect((20.0, 0.0, 20.0), Ltr, true, false),
                    rect((0.0, LINE, 40.0), Ltr, false, false),
                    rect((0.0, 2.0 * LINE, 20.0), Ltr, false, true),
                ],
            ),
            (
                "a range ending where a line starts ends on the line before",
                LaidOutLines::new("one two", &[(0, Ltr), (4, Ltr)]),
                span(1, 4),
                vec![rect((10.0, 0.0, 30.0), Ltr, true, true)],
            ),
            (
                "a right-to-left line after a left-to-right one",
                LaidOutLines::new("abc def", &[(0, Ltr), (4, Rtl)]),
                span(2, 6),
                vec![
                    rect((20.0, 0.0, 20.0), Ltr, true, false),
                    rect((WIDTH - 20.0, LINE, 20.0), Rtl, false, true),
                ],
            ),
            (
                "an empty range is its caret",
                LaidOutLines::new("abc", &[(0, Ltr)]),
                span(2, 2),
                vec![rect((20.0, 0.0, 0.0), Ltr, true, true)],
            ),
            (
                "ends inside a surrogate pair cover the scalar",
                LaidOutLines::new("a😀b😀", &[(0, Ltr)]),
                span(2, 5),
                vec![rect((10.0, 0.0, 30.0), Ltr, true, true)],
            ),
            (
                "a whole line scrolled past both edges of the box holds neither end",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((30.0, 0.0, 50.0, LINE)),
                span(0, 11),
                vec![rect((30.0, 0.0, 50.0), Ltr, false, false)],
            ),
            (
                "a right-to-left line cut at its start's right edge",
                LaidOutLines::new("abc def", &[(0, Rtl)]).shown_in((0.0, 0.0, 85.0, LINE)),
                span(1, 3),
                vec![rect((WIDTH - 30.0, 0.0, 15.0), Rtl, false, true)],
            ),
            (
                "the last line scrolled out below the box is dropped",
                LaidOutLines::new("one two three", &[(0, Ltr), (4, Ltr), (8, Ltr)]).shown_in((
                    0.0,
                    0.0,
                    400.0,
                    2.0 * LINE,
                )),
                span(2, 10),
                vec![
                    rect((20.0, 0.0, 20.0), Ltr, true, false),
                    rect((0.0, LINE, 40.0), Ltr, false, false),
                ],
            ),
            (
                "a caret scrolled out of the box is no rectangle",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((30.0, 0.0, 50.0, LINE)),
                span(11, 11),
                vec![],
            ),
        ];
        for (case, layout, range, expected) in rows {
            assert_eq!(selection_rects(&layout, range), Ok(expected), "{case}");
        }
    }

    #[test]
    fn the_handles_stand_on_the_starts_leading_and_the_ends_trailing_edge() {
        use TextDirection::{Ltr, Rtl};
        let edge = |x: f64, y: f64| Bounds::new(Point::new(x, y), Size::new(0.0, LINE));
        let rows: [(&str, LaidOutLines, Utf16Range, Vec<Bounds<f64>>); 4] = [
            (
                "a start scrolled out of the box has no handle",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((30.0, 0.0, 900.0, LINE)),
                span(0, 11),
                vec![edge(110.0, 0.0)],
            ),
            (
                "one left-to-right line",
                LaidOutLines::new("hello world", &[(0, Ltr)]),
                span(6, 11),
                vec![edge(60.0, 0.0), edge(110.0, 0.0)],
            ),
            (
                "one right-to-left line",
                LaidOutLines::new("abc def", &[(0, Rtl)]),
                span(1, 3),
                vec![edge(WIDTH - 10.0, 0.0), edge(WIDTH - 30.0, 0.0)],
            ),
            (
                "from a left-to-right line into a right-to-left one",
                LaidOutLines::new("abc def", &[(0, Ltr), (4, Rtl)]),
                span(2, 6),
                vec![edge(20.0, 0.0), edge(WIDTH - 20.0, LINE)],
            ),
        ];
        for (case, layout, range, expected) in rows {
            let rects = selection_rects(&layout, range).expect("the layout answers");
            let edges: Vec<Bounds<f64>> = SelectionRect::handle_edges(&rects).collect();
            assert_eq!(edges, expected, "{case}");
        }
    }

    /// The caret is answered where it stands while the field shows it, on
    /// the shown part's edge included (a zero-wide caret there is not an
    /// empty rectangle to drop), and moved to the nearest edge of the shown
    /// part when it is scrolled out; a field that shows nothing has none.
    #[test]
    fn the_caret_stays_inside_the_part_of_the_field_the_window_shows() {
        use TextDirection::Ltr;
        let caret = |x: f64| Some(Bounds::new(Point::new(x, 0.0), Size::new(0.0, LINE)));
        let rows: [(&str, LaidOutLines, usize, Option<Bounds<f64>>); 5] = [
            (
                "inside the shown part",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((0.0, 0.0, 200.0, LINE)),
                3,
                caret(30.0),
            ),
            (
                "on the shown part's right edge",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((0.0, 0.0, 80.0, LINE)),
                8,
                caret(80.0),
            ),
            (
                "scrolled out to the right",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((0.0, 0.0, 50.0, LINE)),
                11,
                caret(50.0),
            ),
            (
                "scrolled out to the left",
                LaidOutLines::new("hello world", &[(0, Ltr)]).shown_in((30.0, 0.0, 50.0, LINE)),
                0,
                caret(30.0),
            ),
            (
                "past the document's end, clamped to it",
                LaidOutLines::new("abc", &[(0, Ltr)]),
                99,
                caret(30.0),
            ),
        ];
        for (case, layout, at, expected) in rows {
            assert_eq!(
                caret_in(&layout, Utf16Offset::new(at)),
                Ok(expected),
                "{case}"
            );
        }
        let hidden = LaidOutLines::new("abc", &[(0, Ltr)]).shown_in((0.0, 0.0, f64::NAN, LINE));
        assert_eq!(
            caret_in(&hidden, Utf16Offset::ZERO),
            Ok(None),
            "geometry that is not finite"
        );
    }

    /// The platform's gestures begin on the field, and within a handle's
    /// reach only where nothing else takes the press: a control there keeps
    /// it, and a point past the reach is nobody's.
    #[test]
    fn a_gesture_begins_on_the_field_or_on_a_handle_nothing_covers() {
        use TextDirection::Ltr;
        let layout = LaidOutLines::new("hello world", &[(0, Ltr)]);
        let rects = selection_rects(&layout, span(6, 11)).expect("the layout answers");
        let beside_the_end = Point::new(120.0, LINE / 2.0);
        let rows = [
            (
                "on the field",
                PressTarget::Field,
                Point::new(30.0, 5.0),
                true,
            ),
            (
                "beside a handle, nothing there",
                PressTarget::Nothing,
                beside_the_end,
                true,
            ),
            (
                "beside a handle, a control there",
                PressTarget::Other,
                beside_the_end,
                false,
            ),
            (
                "past the reach",
                PressTarget::Nothing,
                Point::new(200.0, 5.0),
                false,
            ),
        ];
        for (case, target, point, begins) in rows {
            assert_eq!(
                gesture_begins(target, point, &rects, 22.0),
                begins,
                "{case}"
            );
        }
    }
}
