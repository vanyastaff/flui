//! A field of many lines: how tall it is and how a caret moves through it by line (ADR-0485).

use std::ops::{Bound, Range, RangeBounds};

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{ToValue, Value};
use flui_painting::typography::{LineSide, TextPosition};
use flui_painting::{TextMeasurement, TextMeasurementError};
use flui_rendering::RenderUpdateImpact;

use super::{FieldText, RenderEditable};

/// How many lines an editable field shows.
///
/// A field shows [`ONE`](Self::ONE) line by default: its text stays on that
/// line and scrolls sideways. A field of many lines wraps its text at its
/// width, keeps the line breaks typed or pasted into it, grows with its text
/// between the least and the most lines it is given, and scrolls vertically
/// past them.
///
/// ```
/// use flui_objects::FieldLines;
///
/// // A comment box: three lines at rest, eight at most.
/// let comment = FieldLines::many(3..=8);
/// // A message field that grows without a limit of its own.
/// let message = FieldLines::many(..);
/// assert!(FieldLines::ONE.is_one() && !comment.is_one() && comment != message);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FieldLines(Rows);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Rows {
    #[default]
    One,
    Many {
        least: u32,
        most: Option<u32>,
    },
    Fill,
}

impl FieldLines {
    /// One line, scrolled sideways.
    pub const ONE: Self = Self(Rows::One);

    /// As many lines as the field's constraints have room for, whatever the
    /// text: an editor that fills its pane. Where the height is unbounded the
    /// field is as tall as its text.
    pub const FILL: Self = Self(Rows::Fill);

    /// Many lines: as tall as the text, but no shorter than the first bound
    /// of `lines` and no taller than the second. A missing bound does not
    /// limit that side; a field always has room for one line, and a second
    /// bound under the first counts as the first.
    #[must_use]
    pub fn many(lines: impl RangeBounds<u32>) -> Self {
        let least = match lines.start_bound() {
            Bound::Included(&least) => least,
            Bound::Excluded(&below) => below.saturating_add(1),
            Bound::Unbounded => 1,
        }
        .max(1);
        let most = match lines.end_bound() {
            Bound::Included(&most) => Some(most),
            Bound::Excluded(&above) => Some(above.saturating_sub(1)),
            Bound::Unbounded => None,
        };
        Self(Rows::Many {
            least,
            most: most.map(|most| most.max(least)),
        })
    }

    /// Whether the field holds one line, and so no line break.
    #[must_use]
    pub const fn is_one(self) -> bool {
        matches!(self.0, Rows::One)
    }

    /// The height of a field whose text is `text` tall and whose line is
    /// `line` tall, before its constraints: `room` is their greatest height.
    pub(super) fn height(self, text: f64, line: f64, room: f64) -> f64 {
        match self.0 {
            Rows::Many { least, most } => {
                let grown = text.max(f64::from(least) * line);
                most.map_or(grown, |most| grown.min(f64::from(most) * line))
            }
            Rows::Fill if room.is_finite() => room,
            Rows::One | Rows::Fill => text,
        }
    }
}

impl ToValue for FieldLines {
    fn to_value(&self) -> Value<'_> {
        Value::Variant {
            ty: "FieldLines",
            name: match self.0 {
                Rows::One => "One",
                Rows::Many { .. } => "Many",
                Rows::Fill => "Fill",
            },
        }
    }
}

/// How far a caret moves up or down the lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a caret moves by a line or by a page, up or down"
)]
pub enum LineStep {
    /// To the line above.
    LineUp,
    /// To the line below.
    LineDown,
    /// Up by what the field shows at once, less one line kept in view.
    PageUp,
    /// Down by what the field shows at once, less one line kept in view.
    PageDown,
}

/// Where a [`LineStep`] took a caret.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct LineMove {
    /// The caret's new position.
    pub position: TextPosition,
    /// The x the caret aims for, to hand to the next step: a run of steps
    /// through a short line comes back out at the x it went in at.
    pub x: f64,
}

/// What a field of many lines keeps beside its text: how many it shows and the height of one.
#[derive(Debug)]
pub(super) struct ManyLines {
    lines: FieldLines,
    /// An empty line in the text's style ([`line_of`]), whose height the
    /// least and the most lines multiply. It keeps its layout between the
    /// field's.
    line: FieldText,
}

/// An empty line with the style, direction, language and sizing of `text`.
fn line_of(text: &FieldText) -> FieldText {
    let mut line = FieldText::new(String::new(), text.style().clone(), text.text_direction());
    take_style(&mut line, text);
    line
}

/// Gives the empty `line` the style, direction, language and sizing of `text`. A line that has
/// them keeps its layout.
fn take_style(line: &mut FieldText, text: &FieldText) {
    let _ = line.set("", &[], text.style());
    let _ = line.set_text_direction(text.text_direction());
    let _ = line.set_language(text.language());
    let _ = line.set_text_sizing(text.text_sizing().cloned());
    let _ = line.set_font_weight_adjustment(text.font_weight_adjustment());
}

impl ManyLines {
    /// `lines` lines of a field that shows `text`.
    pub(super) fn new(lines: FieldLines, text: &FieldText) -> Self {
        Self {
            lines,
            line: line_of(text),
        }
    }

    pub(super) fn lines(&self) -> FieldLines {
        self.lines
    }

    pub(super) fn set_lines(&mut self, lines: FieldLines) -> RenderUpdateImpact {
        if self.lines == lines {
            return RenderUpdateImpact::NONE;
        }
        self.lines = lines;
        RenderUpdateImpact::LAYOUT
    }

    /// The height of one line of `text`.
    pub(super) fn line_height(
        &mut self,
        text: &FieldText,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        take_style(&mut self.line, text);
        self.line.layout(measurement, 0.0, f64::INFINITY)?;
        Ok(self.line.size().height)
    }

    /// The height of one line of `text`, for a layout that commits nothing.
    pub(super) fn dry_line_height(
        text: &FieldText,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        let line = line_of(text).dry_size(measurement, 0.0, f64::INFINITY)?;
        Ok(line.height)
    }
}

impl RenderEditable {
    /// The text of the line the caret at `position` is painted on, its hard
    /// break left out: where Home and End take that caret. The line of a
    /// caret at a soft wrap follows its affinity. `None` before layout.
    #[must_use]
    pub fn line_range_at(&self, position: TextPosition) -> Option<Range<usize>> {
        if !self.text.has_layout() {
            return None;
        }
        let line = self.text.line_of(self.clamped(position));
        self.text.line_bounds(line).map(|bounds| bounds.text)
    }

    /// Moves a caret at `from` by `step`, aiming for `x` of the text, or for
    /// the caret's own x when a run of steps starts here.
    ///
    /// `None` when no line lies that way, or before layout. A page always
    /// moves by one line at least and stops at the first and the last line.
    #[must_use]
    pub fn step_by_line(
        &self,
        from: TextPosition,
        step: LineStep,
        x: Option<f64>,
    ) -> Option<LineMove> {
        if !self.text.has_layout() {
            return None;
        }
        let from = self.clamped(from);
        let line = self.text.line_of(from);
        let bounds = self.text.line_bounds(line)?;
        let (up, page) = match step {
            LineStep::LineUp => (true, false),
            LineStep::LineDown => (false, false),
            LineStep::PageUp => (true, true),
            LineStep::PageDown => (false, true),
        };
        let neighbour = if up { line.checked_sub(1)? } else { line + 1 };
        let neighbour = self.text.line_bounds(neighbour)?;
        let mut y = f64::midpoint(neighbour.top, neighbour.bottom);
        if page {
            let height = bounds.bottom - bounds.top;
            let shown = self.text_scroll.viewport_dimension();
            let middle = f64::midpoint(bounds.top, bounds.bottom);
            let by = shown - height;
            y = if up {
                y.min(middle - by)
            } else {
                y.max(middle + by)
            };
        }
        let x = x.unwrap_or_else(|| self.text.offset_for_caret(from).dx);
        Some(LineMove {
            position: self.text.position_for_offset(Offset::new(x, y)),
            x,
        })
    }

    /// Where a caret at `from` goes one step to `side` of the screen, over the text painted there:
    /// [`TextPainter::step_to_side`](flui_painting::TextPainter::step_to_side), which also says
    /// what `unit` answers. `None` before layout.
    #[must_use]
    pub fn step_to_side(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> Option<TextPosition> {
        self.text.has_layout().then(|| {
            let from = self.clamped(from);
            self.clamped(self.text.step_to_side(from, side, unit))
        })
    }

    /// The way the paragraph of a caret at `position` reads:
    /// [`TextPainter::reading_direction`](flui_painting::TextPainter::reading_direction). `None`
    /// before layout.
    #[must_use]
    pub fn reading_direction(&self, position: TextPosition) -> Option<TextDirection> {
        (self.text.has_layout()).then(|| self.text.reading_direction(self.clamped(position)))
    }

    /// Where a caret stands at the `side` end of what is painted of `range`, when that is on one
    /// line. `None` for a range over several lines, whose ends are its first byte and its last, and
    /// before layout.
    #[must_use]
    pub fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        if !self.text.has_layout() {
            return None;
        }
        let line = |position| self.text.line_of(self.clamped(position));
        if line(TextPosition::downstream(range.start)) != line(TextPosition::upstream(range.end)) {
            return None;
        }
        let boxes = self.text.boxes_for_selection(range);
        let edge = match side {
            LineSide::Left => boxes.first()?.rect.left(),
            LineSide::Right => boxes.last()?.rect.right(),
        };
        let middle = boxes.first()?.rect.center().y;
        Some(self.clamped(self.text.position_for_offset(Offset::new(edge, middle))))
    }
}
