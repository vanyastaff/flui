//! The text a field lays out, in the painter that serves its number of lines, with the
//! placeholders its inline children stand at.

use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::typography::{
    InlineSpan, LineSide, PlaceholderAlignment, PlaceholderSpan, SharedText, TextAlign,
    TextBaseline, TextBox, TextDecoration, TextLanguage, TextLineBounds, TextLineLayout,
    TextPosition, TextRange, TextSpan, TextStyle,
};
use flui_painting::{
    Canvas, Invalidation, LinesMemo, LongTextPainter, TextConstraints, TextMeasurement,
    TextMeasurementError, TextPainter, TextSizing,
};
use smallvec::SmallVec;

/// Lines of the field's text as one layout describes them: counted from their own first byte, line
/// and top.
#[derive(Clone, Copy, Debug)]
pub(super) struct LaidLines<'a> {
    /// The text the lines hold.
    pub(super) text: &'a str,
    pub(super) lines: &'a [TextLineLayout],
    /// The byte of the whole text that `text` starts at.
    pub(super) start: usize,
    /// How far down the text they start.
    pub(super) top: f64,
    /// What was kept of the lines, where they are laid out apart from the rest of the text.
    pub(super) memo: Option<&'a LinesMemo>,
}

/// A field's text with its style, laid out and painted: one line as one
/// paragraph, and many in blocks, since a text of many may be long (ADR-0492).
///
/// A placeholder is one U+FFFC of the text at a byte the field names, its box on the baseline and
/// sized by the measurement (ADR-0452 §5).
#[derive(Debug)]
pub(super) enum FieldText {
    Line(Box<Line>),
    Lines(Box<BlockLines>),
}

/// Multi-line block layout paired with the last shared text buffer for `O(1)` non-edit checks.
#[derive(Debug)]
pub(super) struct BlockLines {
    painter: LongTextPainter,
    shared: Option<SharedText>,
}

/// A text on one line: one span, cut where its placeholders stand.
#[derive(Debug)]
pub(super) struct Line {
    painter: TextPainter,
    /// `None` for a text with no placeholder, whose one span holds it.
    embedding: Option<Box<Embedding>>,
}

/// A text with placeholders in it, whole.
#[derive(Debug)]
struct Embedding {
    text: SharedText,
    /// The byte of each placeholder's character, in text order.
    placeholders: Vec<usize>,
}

#[inline]
fn same_shared(a: &SharedText, b: &SharedText) -> bool {
    std::ptr::eq(a.as_str().as_ptr(), b.as_str().as_ptr()) && a.len() == b.len()
}

/// Asks whichever painter there is.
macro_rules! ask {
    ($text:expr, $painter:ident => $answer:expr) => {
        match $text {
            FieldText::Line(line) => {
                let $painter = &line.painter;
                $answer
            }
            FieldText::Lines(lines) => {
                let $painter = &lines.painter;
                $answer
            }
        }
    };
}

/// Whether each of `placeholders` starts a U+FFFC of `text`, in its order.
fn are_in(text: &str, placeholders: &[usize]) -> bool {
    placeholders.is_sorted_by(|a, b| a < b)
        && placeholders.iter().all(|&at| {
            text.get(at..)
                .is_some_and(|rest| rest.starts_with(PlaceholderSpan::TEXT))
        })
}

impl Line {
    /// `text` in `style`, with a measured placeholder at each of `placeholders`.
    fn embedding_span(text: &str, placeholders: &[usize], style: TextStyle) -> InlineSpan {
        let mut parts: Vec<InlineSpan> = Vec::with_capacity(2 * placeholders.len() + 1);
        let words = |parts: &mut Vec<InlineSpan>, words: &str| {
            if !words.is_empty() {
                parts.push(TextSpan::new(words).into());
            }
        };
        let mut from = 0;
        for &at in placeholders {
            words(&mut parts, &text[from..at]);
            parts.push(PlaceholderSpan::measured(PlaceholderAlignment::Baseline).into());
            from = at + PlaceholderSpan::TEXT.len();
        }
        words(&mut parts, &text[from..]);
        TextSpan::with_children(parts).with_style(style).into()
    }

    fn root(&self) -> &TextSpan {
        let Some(InlineSpan::Text(root)) = self.painter.text() else {
            unreachable!("BUG: a field's line is a span of text");
        };
        root
    }

    fn text(&self) -> &str {
        match &self.embedding {
            Some(embedding) => embedding.text.as_str(),
            None => self.root().text.as_deref().unwrap_or_default(),
        }
    }

    fn shared_text(&self) -> Option<&SharedText> {
        match &self.embedding {
            Some(embedding) => Some(&embedding.text),
            None => self.root().text.as_ref(),
        }
    }

    fn style(&self) -> &TextStyle {
        let style = self.root().style.as_ref();
        style.expect("BUG: a field's line has a style")
    }

    fn placeholders(&self) -> &[usize] {
        self.embedding
            .as_ref()
            .map_or(&[], |embedding| &embedding.placeholders)
    }

    fn set(&mut self, text: &str, placeholders: &[usize], style: &TextStyle) -> Invalidation {
        if (self.text(), self.placeholders(), self.style()) == (text, placeholders, style) {
            return Invalidation::None;
        }
        self.apply_shared(SharedText::from(text), placeholders, style)
    }

    fn apply_shared(
        &mut self,
        text: SharedText,
        placeholders: &[usize],
        style: &TextStyle,
    ) -> Invalidation {
        let span = if placeholders.is_empty() {
            self.embedding = None;
            TextSpan::styled(text, style.clone()).into()
        } else {
            let span = Self::embedding_span(text.as_str(), placeholders, style.clone());
            self.embedding = Some(Box::new(Embedding {
                text,
                placeholders: placeholders.to_vec(),
            }));
            span
        };
        self.painter.set_text(Some(span))
    }
}

impl FieldText {
    /// `text` on one line.
    pub(super) fn new(text: String, style: TextStyle, direction: TextDirection) -> Self {
        Self::new_shared(SharedText::from(text), style, direction)
    }

    /// `text` on one line, sharing an existing immutable buffer.
    pub(super) fn new_shared(text: SharedText, style: TextStyle, direction: TextDirection) -> Self {
        let painter = TextPainter::new()
            .with_text(TextSpan::styled(text, style))
            .with_text_direction(direction)
            .with_max_lines(Some(1));
        Self::Line(Box::new(Line {
            painter,
            embedding: None,
        }))
    }

    /// Lays the text out on one line or on `many`, with every setting as it was.
    pub(super) fn set_many(&mut self, many: bool) {
        let shared = self.shared_text().cloned();
        let mut other = match &*self {
            Self::Line(line) if many => Self::Lines(Box::new(BlockLines {
                painter: LongTextPainter::new(
                    line.text(),
                    line.style().clone(),
                    self.text_direction(),
                ),
                shared: shared.clone(),
            })),
            Self::Lines(lines) if !many => Self::new_shared(
                shared
                    .clone()
                    .unwrap_or_else(|| SharedText::from(lines.painter.text())),
                lines.painter.style().clone(),
                lines.painter.text_direction(),
            ),
            Self::Line(_) | Self::Lines(_) => return,
        };
        if let Some(shared) = shared {
            let _ = other.set_shared(shared, self.placeholders(), self.style());
        } else {
            let _ = other.set(self.text(), self.placeholders(), self.style());
        }
        let _ = other.set_language(self.language());
        let _ = other.set_text_align(self.text_align());
        let _ = other.set_text_sizing(self.text_sizing().cloned());
        let _ = other.set_font_weight_adjustment(self.font_weight_adjustment());
        *self = other;
    }

    pub(super) fn text(&self) -> &str {
        match self {
            Self::Line(line) => line.text(),
            Self::Lines(lines) => lines.painter.text(),
        }
    }

    pub(super) fn shared_text(&self) -> Option<&SharedText> {
        match self {
            Self::Line(line) => line.shared_text(),
            Self::Lines(lines) => lines.shared.as_ref(),
        }
    }

    pub(super) fn style(&self) -> &TextStyle {
        match self {
            Self::Line(line) => line.style(),
            Self::Lines(lines) => lines.painter.style(),
        }
    }

    /// The byte of each placeholder's character, in text order.
    pub(super) fn placeholders(&self) -> &[usize] {
        match self {
            Self::Line(line) => line.placeholders(),
            Self::Lines(lines) => lines.painter.placeholders(),
        }
    }

    /// Sets the text with its placeholders, and its style. A text of which one placeholder is
    /// not at a U+FFFC, or out of order, is set with none: the count of the children then fails
    /// the layout.
    pub(super) fn set(
        &mut self,
        text: &str,
        placeholders: &[usize],
        style: &TextStyle,
    ) -> Invalidation {
        let placeholders = if are_in(text, placeholders) {
            placeholders
        } else {
            &[]
        };
        match self {
            Self::Line(line) => line.set(text, placeholders, style),
            Self::Lines(lines) => {
                lines.shared = None;
                let styled = if lines.painter.style() == style {
                    Invalidation::None
                } else {
                    lines.painter.set_style(style.clone())
                };
                lines.painter.set_text(text, placeholders).max(styled)
            }
        }
    }

    /// Sets `text` from an already-shared buffer, short-circuiting non-edit rebuilds by pointer
    /// equality in `O(1)` without scanning the document string. Returns `(edited, invalidation)`.
    pub(super) fn set_shared(
        &mut self,
        text: SharedText,
        placeholders: &[usize],
        style: &TextStyle,
    ) -> (bool, Invalidation) {
        let ptr_same = self
            .shared_text()
            .is_some_and(|prev| same_shared(prev, &text));
        if ptr_same && placeholders == self.placeholders() {
            if self.style() == style {
                return (false, Invalidation::None);
            }
            let invalidation = match self {
                Self::Line(line) => line.apply_shared(text, placeholders, style),
                Self::Lines(lines) => lines.painter.set_style(style.clone()),
            };
            return (false, invalidation);
        }
        let edited = !ptr_same && text.as_str() != self.text();
        let valid = if are_in(text.as_str(), placeholders) {
            placeholders
        } else {
            &[]
        };
        if !edited && valid == self.placeholders() && self.style() == style {
            match self {
                Self::Line(line) if valid.is_empty() => {
                    if text.len() > 23 {
                        let _ = line.apply_shared(text, valid, style);
                    }
                }
                Self::Line(line) => {
                    if let Some(embedding) = line.embedding.as_mut() {
                        embedding.text = text;
                    }
                }
                Self::Lines(lines) => {
                    lines.shared = Some(text);
                }
            }
            return (false, Invalidation::None);
        }
        let invalidation = match self {
            Self::Line(line) => line.apply_shared(text, valid, style),
            Self::Lines(lines) => {
                let styled = if lines.painter.style() == style {
                    Invalidation::None
                } else {
                    lines.painter.set_style(style.clone())
                };
                let inv = lines.painter.set_text(text.as_str(), valid).max(styled);
                lines.shared = Some(text);
                inv
            }
        };
        (edited, invalidation)
    }

    pub(super) fn text_align(&self) -> TextAlign {
        ask!(self, painter => painter.text_align())
    }

    /// Whether that changed the alignment.
    pub(super) fn set_text_align(&mut self, align: TextAlign) -> bool {
        let set = match self {
            Self::Line(line) => line.painter.set_text_align(align),
            Self::Lines(lines) => lines.painter.set_text_align(align),
        };
        set != Invalidation::None
    }

    pub(super) fn text_direction(&self) -> TextDirection {
        match self {
            Self::Line(line) => line.painter.text_direction().unwrap_or(TextDirection::Ltr),
            Self::Lines(lines) => lines.painter.text_direction(),
        }
    }

    /// Whether that changed the direction.
    pub(super) fn set_text_direction(&mut self, direction: TextDirection) -> bool {
        if self.text_direction() == direction {
            return false;
        }
        match self {
            Self::Line(line) => line.painter.set_text_direction(Some(direction)),
            Self::Lines(lines) => {
                let _ = lines.painter.set_text_direction(direction);
            }
        }
        true
    }

    pub(super) fn language(&self) -> Option<TextLanguage> {
        ask!(self, painter => painter.language())
    }

    /// Whether that changed the language of the text its style names none for.
    pub(super) fn set_language(&mut self, language: Option<TextLanguage>) -> bool {
        let set = match self {
            Self::Line(line) => line.painter.set_language(language),
            Self::Lines(lines) => lines.painter.set_language(language),
        };
        set != Invalidation::None
    }

    pub(super) fn text_sizing(&self) -> Option<&TextSizing> {
        ask!(self, painter => painter.text_sizing())
    }

    /// Whether that changed how the text is sized.
    pub(super) fn set_text_sizing(&mut self, sizing: Option<TextSizing>) -> bool {
        let changed = self.text_sizing() != sizing.as_ref();
        match self {
            Self::Line(line) => line.painter.set_text_sizing(sizing),
            Self::Lines(lines) => {
                let _ = lines.painter.set_text_sizing(sizing);
            }
        }
        changed
    }

    pub(super) fn font_weight_adjustment(&self) -> i32 {
        ask!(self, painter => painter.font_weight_adjustment())
    }

    /// Whether that changed the weight the text is shaped in.
    pub(super) fn set_font_weight_adjustment(&mut self, adjustment: i32) -> bool {
        let previous = self.font_weight_adjustment();
        match self {
            Self::Line(line) => line.painter.set_font_weight_adjustment(adjustment),
            Self::Lines(lines) => {
                let _ = lines.painter.set_font_weight_adjustment(adjustment);
            }
        }
        self.font_weight_adjustment() != previous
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
            Self::Line(line) => measurement.layout(
                &mut line.painter,
                TextConstraints::of_width(min_width, max_width),
            ),
            Self::Lines(lines) => lines.painter.layout(measurement, min_width, max_width),
        }
    }

    pub(super) fn dry_size(
        &self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
    ) -> Result<Size<f64>, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.dry_size(
                &line.painter,
                TextConstraints::of_width(min_width, max_width),
            ),
            Self::Lines(lines) => lines.painter.dry_size(measurement, min_width, max_width),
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
                &line.painter,
                TextConstraints::of_width(min_width, max_width),
                baseline,
            ),
            Self::Lines(lines) => lines
                .painter
                .dry_baseline(measurement, min_width, max_width, baseline)
                .map(Some),
        }
    }

    pub(super) fn min_intrinsic_width(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.min_intrinsic_width(&line.painter),
            Self::Lines(lines) => Ok(lines.painter.intrinsic_widths(measurement)?.0),
        }
    }

    pub(super) fn max_intrinsic_width(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        match self {
            Self::Line(line) => measurement.max_intrinsic_width(&line.painter),
            Self::Lines(lines) => Ok(lines.painter.intrinsic_widths(measurement)?.1),
        }
    }

    // ===== Queries, after a layout =====

    pub(super) fn size(&self) -> Size<f64> {
        ask!(self, painter => painter.size())
    }

    pub(super) fn first_baseline(&self, baseline: TextBaseline) -> f64 {
        match self {
            Self::Line(line) => line.painter.compute_distance_to_actual_baseline(baseline),
            Self::Lines(lines) => lines.painter.first_baseline(baseline),
        }
    }

    /// Where the lines have the box of each placeholder, in text order; `None` for one on a line
    /// that is not shown.
    pub(super) fn placeholder_rects(&self) -> SmallVec<[Option<Rect>; 4]> {
        match self {
            Self::Line(line) if line.embedding.is_none() => SmallVec::new(),
            Self::Line(line) => line.painter.placeholder_rects().into(),
            Self::Lines(lines) => lines.painter.placeholder_rects().collect(),
        }
    }

    pub(super) fn offset_for_caret(&self, position: TextPosition) -> Offset<f64> {
        ask!(self, painter => painter.offset_for_caret(position))
    }

    pub(super) fn position_for_offset(&self, point: Offset<f64>) -> TextPosition {
        ask!(self, painter => painter.position_for_offset(point))
    }

    pub(super) fn step_to_side(
        &self,
        from: TextPosition,
        side: LineSide,
        unit: impl Fn(&str, usize, bool) -> usize,
    ) -> TextPosition {
        ask!(self, painter => painter.step_to_side(from, side, unit))
    }

    pub(super) fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        ask!(self, painter => painter.painted_edge(range, side))
    }

    pub(super) fn reading_direction(&self, position: TextPosition) -> TextDirection {
        ask!(self, painter => painter.reading_direction(position))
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

    /// The lines of the last layout, by the paragraph or block they were laid out in.
    pub(super) fn laid_lines(&self) -> impl Iterator<Item = LaidLines<'_>> {
        let (line, blocks) = match self {
            Self::Line(line) => {
                let laid = LaidLines {
                    text: line.text(),
                    lines: line.painter.line_layouts(),
                    start: 0,
                    top: 0.0,
                    memo: None,
                };
                (Some(laid), None)
            }
            Self::Lines(lines) => (None, Some(lines.painter.line_layouts())),
        };
        let blocks = blocks.into_iter().flatten().map(|block| LaidLines {
            text: block.text,
            lines: block.lines,
            start: block.start,
            top: block.top,
            memo: Some(block.memo),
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
            Self::Line(line) => line
                .painter
                .paint_with_decorations(canvas, offset, decorated),
            Self::Lines(lines) => lines.painter.paint(canvas, offset, shown, decorated),
        }
    }
}
