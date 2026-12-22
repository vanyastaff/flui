//! A field of many lines: how tall it is, how its text scrolls inside it and
//! how a caret moves through it by line (ADR-0483).

use std::ops::{Bound, Range, RangeBounds};

use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{ToValue, Value};
use flui_foundation::panic::FirstPanic;
use flui_painting::typography::{InlineSpan, TextPosition, TextSpan};
use flui_painting::{TextMeasurement, TextMeasurementError, TextPainter};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::view::{ScrollPosition, ViewportLayout, ViewportOffset};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use super::RenderEditable;
use crate::subscription::RenderSubscription;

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

/// Lengths under this are rounding of the lines' `f32` heights, not text left
/// out of view.
const ROUNDING: f64 = 1e-2;

/// What a field of many lines keeps beside its text: how many it shows, the
/// offset its text is scrolled to and the height of one line.
#[derive(Debug)]
pub(super) struct LinesViewport {
    lines: FieldLines,
    position: ScrollPosition,
    /// An empty line in the text's root style ([`line_of`]), whose height the
    /// least and the most lines multiply. It keeps its layout between the
    /// field's.
    line: TextPainter,
    /// Marks the field for paint when `position` moves, while it is attached.
    listening: Option<RenderSubscription>,
    /// The caret or the text changed since the last layout.
    pub(super) reveal: bool,
}

/// An empty line in the root style, direction and sizing of `text`.
fn line_of(text: &TextPainter) -> TextPainter {
    let mut line = TextPainter::new().with_max_lines(Some(1));
    take_style(&mut line, text);
    line
}

/// Gives the empty `line` the root style, direction and sizing of `text`. A
/// line that has them keeps its layout.
fn take_style(line: &mut TextPainter, text: &TextPainter) {
    let style = text.text().and_then(InlineSpan::style);
    if line.text().is_none() || line.text().and_then(InlineSpan::style) != style {
        let empty = match style.cloned() {
            Some(style) => TextSpan::styled("", style),
            None => TextSpan::new(""),
        };
        let _ = line.set_text(Some(empty.into()));
    }
    line.set_text_direction(text.text_direction());
    line.set_text_sizing(text.text_sizing().cloned());
    line.set_font_weight_adjustment(text.font_weight_adjustment());
}

impl LinesViewport {
    pub(super) fn new(lines: FieldLines, position: ScrollPosition) -> Self {
        Self {
            lines,
            position,
            line: TextPainter::new().with_max_lines(Some(1)),
            listening: None,
            reveal: true,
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

    /// How far down the text the field shows.
    pub(super) fn pixels(&self) -> f64 {
        self.position.pixels()
    }

    /// Scrolls through `position` from now on, marking the field through
    /// `handle` while it is attached.
    pub(super) fn set_position(
        &mut self,
        position: ScrollPosition,
        handle: Option<&LocalRenderInvalidationHandle>,
    ) -> RenderUpdateImpact {
        if self.position.ptr_eq(&position) {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        let outgoing = std::mem::replace(&mut self.position, position);
        self.listen(handle, &mut failure);
        failure.retire(outgoing);
        failure.resume();
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// Repaints the field and publishes its text's new place whenever the
    /// offset moves, for as long as `handle`'s node is attached. Nothing is
    /// listened to without a handle.
    pub(super) fn listen(
        &mut self,
        handle: Option<&LocalRenderInvalidationHandle>,
        failure: &mut FirstPanic,
    ) {
        self.close(failure);
        self.listening = RenderSubscription::subscribe(
            || Some(self.position.listenable()),
            handle,
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
            failure,
        );
    }

    pub(super) fn close(&mut self, failure: &mut FirstPanic) {
        if let Some(listening) = self.listening.take() {
            listening.close(failure);
        }
    }

    /// The height of one line of `text`.
    pub(super) fn line_height(
        &mut self,
        text: &TextPainter,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        take_style(&mut self.line, text);
        measurement.layout(&mut self.line, 0.0, f64::INFINITY)?;
        Ok(self.line.height())
    }

    /// The height of one line of `text`, for a layout that commits nothing.
    pub(super) fn dry_line_height(
        text: &TextPainter,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        Ok(measurement
            .dry_size(&line_of(text), 0.0, f64::INFINITY)?
            .height)
    }

    /// Publishes a field `extent` tall over text `text` tall and, for a caret
    /// whose line is `shown`, scrolls by the least that shows it.
    ///
    /// The scroll is part of the layout that moved the caret, so the frame
    /// that paints the edit paints it in view.
    pub(super) fn commit(
        &mut self,
        extent: f64,
        text: f64,
        shown: Option<Range<f64>>,
    ) -> RenderResult<()> {
        let overflow = text - extent;
        let furthest = if overflow > ROUNDING { overflow } else { 0.0 };
        let _ = self.position.apply_viewport_dimension(extent);
        let mut layout = self.position.begin_layout();
        let _ = layout.apply_content_dimensions(0.0, furthest);
        if let Some(line) = shown {
            let from = layout.pixels();
            let to = if line.start < from {
                line.start
            } else if line.end > from + extent + ROUNDING {
                (line.end - extent).min(line.start)
            } else {
                from
            };
            if to != from {
                layout.correct_by(to.clamp(0.0, furthest) - from);
            }
        }
        self.reveal = false;
        self.position.accept_layout(layout)
    }

    /// Whether any part of a line between `top` and `bottom` of the text was
    /// in view when the field was last laid out.
    pub(super) fn showed(&self, line: &Range<f64>) -> bool {
        let from = self.position.pixels();
        line.end > from && line.start < from + self.position.viewport_dimension()
    }
}

impl RenderEditable {
    /// The text of the line the caret at `position` is painted on, its hard
    /// break left out: where Home and End take that caret. The line of a
    /// caret at a soft wrap follows its affinity. `None` before layout.
    #[must_use]
    pub fn line_range_at(&self, position: TextPosition) -> Option<Range<usize>> {
        if !self.painter.has_layout() {
            return None;
        }
        let line = self.painter.line_of(self.clamped(position));
        self.painter.line_bounds(line).map(|bounds| bounds.text)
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
        if !self.painter.has_layout() {
            return None;
        }
        let from = self.clamped(from);
        let line = self.painter.line_of(from);
        let bounds = self.painter.line_bounds(line)?;
        let (up, page) = match step {
            LineStep::LineUp => (true, false),
            LineStep::LineDown => (false, false),
            LineStep::PageUp => (true, true),
            LineStep::PageDown => (false, true),
        };
        let neighbour = if up {
            line.checked_sub(1)?
        } else {
            line.checked_add(1)?
        };
        let neighbour = self.painter.line_bounds(neighbour)?;
        let mut y = f64::midpoint(neighbour.top, neighbour.bottom);
        if page {
            let height = bounds.bottom - bounds.top;
            let shown = self
                .many
                .as_ref()
                .map_or(0.0, |many| many.position.viewport_dimension());
            let middle = f64::midpoint(bounds.top, bounds.bottom);
            let by = (shown - height).max(0.0);
            y = if up {
                y.min(middle - by).max(0.0)
            } else {
                y.max(middle + by)
            };
        }
        let x = x.unwrap_or_else(|| self.painter.offset_for_caret(from).dx);
        Some(LineMove {
            position: self.painter.position_for_offset(Offset::new(x, y)),
            x,
        })
    }
}
