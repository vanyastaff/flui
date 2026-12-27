//! The text a field lays out, in the painter that serves its number of lines.

use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_painting::typography::{
    InlineSpan, TextAlign, TextBaseline, TextBox, TextDecoration, TextLineBounds, TextPosition,
    TextRange, TextSpan, TextStyle,
};
use flui_painting::{
    Canvas, Invalidation, LongTextPainter, TextConstraints, TextMeasurement, TextMeasurementError,
    TextPainter, TextSizing,
};

use crate::text::runs::LaidLines;

/// A field's text with its style, laid out and painted: one line as one
/// paragraph, and many in blocks, since a text of many may be long (ADR-0492).
#[derive(Debug)]
pub(super) enum FieldText {
    Line(Box<TextPainter>),
    Lines(Box<LongTextPainter>),
}

/// Asks whichever painter there is.
macro_rules! ask {
    ($text:expr, $painter:ident => $answer:expr) => {
        match $text {
            FieldText::Line($painter) => $answer,
            FieldText::Lines($painter) => $answer,
        }
    };
}

fn span(text: String, style: TextStyle) -> InlineSpan {
    TextSpan::styled(text, style).into()
}

impl FieldText {
    /// `text` on one line.
    pub(super) fn new(text: String, style: TextStyle, direction: TextDirection) -> Self {
        Self::Line(Box::new(
            TextPainter::new()
                .with_text(span(text, style))
                .with_text_direction(direction)
                .with_max_lines(Some(1)),
        ))
    }

    /// Lays the text out on one line or on `many`, with every setting as it was.
    pub(super) fn set_many(&mut self, many: bool) {
        *self = match self {
            Self::Line(line) if many => {
                let (text, style) = span_of(line);
                let direction = line.text_direction().unwrap_or(TextDirection::Ltr);
                let mut lines = LongTextPainter::new(text, style.clone(), direction);
                let _ = lines.set_text_align(line.text_align());
                let _ = lines.set_text_sizing(line.text_sizing().cloned());
                let _ = lines.set_font_weight_adjustment(line.font_weight_adjustment());
                Self::Lines(Box::new(lines))
            }
            Self::Lines(lines) if !many => {
                let text = lines.text().to_owned();
                let mut line = Self::new(text, lines.style().clone(), lines.text_direction());
                let _ = line.set_text_align(lines.text_align());
                line.set_text_sizing(lines.text_sizing().cloned());
                line.set_font_weight_adjustment(lines.font_weight_adjustment());
                line
            }
            Self::Line(_) | Self::Lines(_) => return,
        };
    }

    pub(super) fn text(&self) -> &str {
        match self {
            Self::Line(line) => span_of(line).0,
            Self::Lines(lines) => lines.text(),
        }
    }

    pub(super) fn style(&self) -> &TextStyle {
        match self {
            Self::Line(line) => span_of(line).1,
            Self::Lines(lines) => lines.style(),
        }
    }

    pub(super) fn set(&mut self, text: &str, style: &TextStyle) -> Invalidation {
        match self {
            Self::Line(line) => {
                if span_of(line) == (text, style) {
                    return Invalidation::None;
                }
                line.set_text(Some(span(text.to_owned(), style.clone())))
            }
            Self::Lines(lines) => {
                let styled = if lines.style() == style {
                    Invalidation::None
                } else {
                    lines.set_style(style.clone())
                };
                lines.set_text(text, &[]).max(styled)
            }
        }
    }

    pub(super) fn text_align(&self) -> TextAlign {
        ask!(self, painter => painter.text_align())
    }

    /// Whether that changed the alignment.
    pub(super) fn set_text_align(&mut self, align: TextAlign) -> bool {
        ask!(self, painter => painter.set_text_align(align)) != Invalidation::None
    }

    pub(super) fn text_direction(&self) -> TextDirection {
        match self {
            Self::Line(line) => line.text_direction().unwrap_or(TextDirection::Ltr),
            Self::Lines(lines) => lines.text_direction(),
        }
    }

    /// Whether that changed the direction.
    pub(super) fn set_text_direction(&mut self, direction: TextDirection) -> bool {
        if self.text_direction() == direction {
            return false;
        }
        match self {
            Self::Line(line) => line.set_text_direction(Some(direction)),
            Self::Lines(lines) => {
                let _ = lines.set_text_direction(direction);
            }
        }
        true
    }

    pub(super) fn text_sizing(&self) -> Option<&TextSizing> {
        ask!(self, painter => painter.text_sizing())
    }

    /// Whether that changed how the text is sized.
    pub(super) fn set_text_sizing(&mut self, sizing: Option<TextSizing>) -> bool {
        let changed = self.text_sizing() != sizing.as_ref();
        match self {
            Self::Line(line) => line.set_text_sizing(sizing),
            Self::Lines(lines) => {
                let _ = lines.set_text_sizing(sizing);
            }
        }
        changed
    }

    pub(super) fn font_weight_adjustment(&self) -> i32 {
        ask!(self, painter => painter.font_weight_adjustment())
    }

    /// Whether that changed the weight the text is shaped in.
    pub(super) fn set_font_weight_adjustment(&mut self, adjustment: i32) -> bool {
        let changed = self.font_weight_adjustment() != adjustment;
        match self {
            Self::Line(line) => line.set_font_weight_adjustment(adjustment),
            Self::Lines(lines) => {
                let _ = lines.set_font_weight_adjustment(adjustment);
            }
        }
        changed
    }

    // ===== Layout =====

    pub(super) fn has_layout(&self) -> bool {
        ask!(self, painter => painter.has_layout())
    }

    pub(super) fn layout(
        &mut self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
    ) -> Result<(), TextMeasurementError> {
        match self {
            Self::Line(line) => {
                measurement.layout(line, TextConstraints::of_width(min_width, max_width))
            }
            Self::Lines(lines) => lines.layout(measurement, min_width, max_width),
        }
    }

    pub(super) fn dry_size(
        &self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
    ) -> Result<Size<f64>, TextMeasurementError> {
        match self {
            Self::Line(line) => {
                measurement.dry_size(line, TextConstraints::of_width(min_width, max_width))
            }
            Self::Lines(lines) => lines.dry_size(measurement, min_width, max_width),
        }
    }

    pub(super) fn dry_baseline(
        &self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
        baseline: TextBaseline,
    ) -> Result<Option<f64>, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.dry_baseline(
                line,
                TextConstraints::of_width(min_width, max_width),
                baseline,
            ),
            Self::Lines(lines) => lines
                .dry_baseline(measurement, min_width, max_width, baseline)
                .map(Some),
        }
    }

    pub(super) fn min_intrinsic_width(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.min_intrinsic_width(line),
            Self::Lines(lines) => Ok(lines.intrinsic_widths(measurement)?.0),
        }
    }

    pub(super) fn max_intrinsic_width(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.max_intrinsic_width(line),
            Self::Lines(lines) => Ok(lines.intrinsic_widths(measurement)?.1),
        }
    }

    // ===== Queries, after a layout =====

    pub(super) fn size(&self) -> Size<f64> {
        ask!(self, painter => painter.size())
    }

    pub(super) fn first_baseline(&self, baseline: TextBaseline) -> f64 {
        match self {
            Self::Line(line) => line.compute_distance_to_actual_baseline(baseline),
            Self::Lines(lines) => lines.first_baseline(baseline),
        }
    }

    pub(super) fn offset_for_caret(&self, position: TextPosition) -> Offset<f64> {
        ask!(self, painter => painter.offset_for_caret(position))
    }

    pub(super) fn position_for_offset(&self, point: Offset<f64>) -> TextPosition {
        ask!(self, painter => painter.position_for_offset(point))
    }

    pub(super) fn line_of(&self, position: TextPosition) -> usize {
        ask!(self, painter => painter.line_of(position))
    }

    pub(super) fn line_bounds(&self, line: usize) -> Option<TextLineBounds> {
        ask!(self, painter => painter.line_bounds(line))
    }

    pub(super) fn lines_between(&self, top: f64, bottom: f64) -> Range<usize> {
        ask!(self, painter => painter.lines_between(top, bottom))
    }

    pub(super) fn boxes_for_selection(&self, range: Range<usize>) -> Vec<TextBox> {
        ask!(self, painter => painter.boxes_for_selection(range.start, range.end))
    }

    pub(super) fn word_boundary(&self, position: TextPosition) -> TextRange {
        ask!(self, painter => painter.word_boundary(position))
    }

    /// The lines of the last layout, by the paragraph or block they were laid out in,
    /// with how far down the text each group's tops count from.
    pub(super) fn laid_lines(&self) -> impl Iterator<Item = (LaidLines<'_>, f64)> {
        let (line, blocks) = match self {
            Self::Line(line) => {
                let laid = LaidLines {
                    text: span_of(line).0,
                    lines: line.line_layouts(),
                    start: 0,
                    first_line: 0,
                };
                (Some((laid, 0.0)), None)
            }
            Self::Lines(lines) => (None, Some(lines.line_layouts())),
        };
        let blocks = blocks.into_iter().flatten().map(|block| {
            let laid = LaidLines {
                text: block.text,
                lines: block.lines,
                start: block.start,
                first_line: block.first_line,
            };
            (laid, block.top)
        });
        line.into_iter().chain(blocks)
    }

    /// Paints the text with its top-left at `offset`, the part of it between
    /// `shown.start` and `shown.end` down it at least, and `decorated` along it.
    pub(super) fn paint(
        &self,
        canvas: &mut Canvas,
        offset: Offset<f64>,
        shown: Range<f64>,
        decorated: &[(Range<usize>, TextDecoration)],
    ) {
        match self {
            Self::Line(line) => line.paint_with_decorations(canvas, offset, decorated),
            Self::Lines(lines) => lines.paint(canvas, offset, shown, decorated),
        }
    }
}

/// The text and style of `line`, whose only span [`FieldText`] gave it.
fn span_of(line: &TextPainter) -> (&str, &TextStyle) {
    let Some(InlineSpan::Text(root)) = line.text() else {
        unreachable!("BUG: a field's line is one span of text");
    };
    let style = root
        .style
        .as_ref()
        .expect("BUG: a field's line has a style");
    (root.text.as_deref().unwrap_or_default(), style)
}
