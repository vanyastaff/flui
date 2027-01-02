//! Explicit numeric preparation over caller-owned shaping resources.

use flui_foundation::geometry::Size;
use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest, TextSizingIntent};
use smallvec::SmallVec;

use super::constraints::ShapedBox;
use super::measure::{ResolvedText, collect_authored_spans};
use super::placeholders::{Boxes, boxes_of};
use super::probe::{NextShaping, Probe};
use super::sizing::{INLINE_REQUESTS, Policy};
use super::{
    DEFAULT_FONT_SIZE, LaidOutText, TextBaseline, TextConstraints, TextMeasurementError,
    TextPainter, TextSizing,
};
use crate::parley_text::{ParagraphLayout, Purpose, ReflowOutcome, ReusableShaping};
use crate::typography::{PlaceholderDimensions, TextLanguage, TextStyle};
use crate::{TextContext, TextLayoutError};

/// One borrowed shaping context, an explicitly selected numeric authority, the language of a text
/// that names none and the boxes of the text's measured placeholders.
/// The context's shared font resources never carry presentation preferences.
#[derive(Debug)]
pub struct TextMeasurement<'a> {
    pub(super) context: &'a mut TextContext,
    pub(super) sizing: &'a TextSizing,
    pub(super) default_language: Option<TextLanguage>,
    pub(super) placeholders: &'a [PlaceholderDimensions],
}

impl<'a> TextMeasurement<'a> {
    /// Bind a measurement to its caller's resources and sizing authority.
    pub fn new(context: &'a mut TextContext, sizing: &'a TextSizing) -> Self {
        Self {
            context,
            sizing,
            default_language: None,
            placeholders: &[],
        }
    }

    /// The language of a text whose painter is set none
    /// ([`TextPainter::set_language`](TextPainter::set_language)) and whose spans name none
    /// (ADR-0574 §2). Unset, none.
    #[must_use]
    pub fn default_language(mut self, language: Option<TextLanguage>) -> Self {
        self.default_language = language;
        self
    }

    /// The boxes of the text's measured placeholders, in ordinal order: one for each of
    /// [`InlineSpan::measured_placeholders`](crate::typography::InlineSpan::measured_placeholders),
    /// or the measurement is refused with
    /// [`PlaceholderCount`](TextLayoutError::PlaceholderCount). Unset, none.
    #[must_use]
    pub fn placeholders(mut self, dimensions: &'a [PlaceholderDimensions]) -> Self {
        self.placeholders = dimensions;
        self
    }

    fn effective_sizing(&self, painter: &TextPainter) -> TextSizing {
        self.sizing.selected(painter.text_sizing.as_ref())
    }

    fn effective_language(&self, painter: &TextPainter) -> Option<TextLanguage> {
        painter.language.or(self.default_language)
    }

    /// Commit the shaped geometry used by paint, caret and selection queries.
    pub fn layout(
        &mut self,
        painter: &mut TextPainter,
        constraints: TextConstraints,
    ) -> Result<(), TextMeasurementError> {
        self.context.note_lent();
        let shaped = match constraints.shaped() {
            Ok(shaped) => shaped,
            Err(error) => {
                painter.mark_needs_layout();
                return Err(error.into());
            }
        };
        let sizing = self.effective_sizing(painter);
        let language = self.effective_language(painter);
        let fonts = TextPainter::font_key(self.context);
        let boxes = match painter.text.as_ref() {
            Some(text) => match boxes_of(text, self.placeholders) {
                Ok(boxes) => boxes,
                Err(error) => {
                    painter.mark_needs_layout();
                    return Err(error.into());
                }
            },
            None => Boxes::new(),
        };
        // Every setter that changes what is shaped drops the current layout, so beside what this
        // measurement brings only the box it is laid out in can have changed here.
        if let Some(cache) = &mut painter.layout_cache
            && cache.is_shaped_under(&fonts, &sizing, language)
            && cache.layout.has_the_boxes(&boxes)
            && (cache.constraints.is_same(&constraints) || cache.move_to_box(constraints, shaped))
        {
            sizing.retain_resolved(&cache.answers);
            // What a measurement under other fonts or another sizing left is not asked for again. The
            // lines of a label are: a box it does not fit is asked of them. So is a text with boxes in
            // it, whose intrinsic widths are read with boxes of other sizes than it is laid out with.
            if !cache.layout.is_label() && boxes.is_empty() {
                painter.next_shaping = NextShaping::default();
            }
            return Ok(());
        }
        let resolved = match resolved(painter, &sizing, boxes, self.context) {
            Ok(resolved) => resolved,
            Err(error) => {
                painter.mark_needs_layout();
                return Err(error);
            }
        };
        painter.commit_layout(
            self.context,
            resolved,
            constraints,
            shaped,
            sizing,
            language,
        )?;
        Ok(())
    }

    /// Commit the shaped geometry and return a [`LaidOutText`] witness bound to
    /// `painter`'s borrow, proving at compile time that post-layout queries can
    /// run without `Option` checks while preventing invalidating mutations.
    pub fn layout_checked<'p>(
        &mut self,
        painter: &'p mut TextPainter,
        constraints: TextConstraints,
    ) -> Result<LaidOutText<'p>, TextMeasurementError> {
        self.layout(painter, constraints)?;
        Ok(painter.expect_laid_out("layout_checked"))
    }

    /// Answers `read` of the painter's text laid out in `shaped`, around the boxes this
    /// measurement gives it; `None` where the painter has no text.
    ///
    /// The layout the painter has answers, or else the [`Probe`] an earlier question left, in
    /// a box of its own: the lines are counted from the shaping either holds, and Parley breaks
    /// that again where counting does not tell them or where the boxes in the text have other
    /// sizes. Only a text neither holds is shaped. What answers for a text not laid out yet, or
    /// laid out around other boxes, is its probe from then on.
    fn probe<R>(
        &mut self,
        painter: &TextPainter,
        shaped: ProbeLayout,
        read: impl FnOnce(&ParagraphLayout) -> R,
    ) -> Result<Option<R>, TextMeasurementError> {
        self.context.note_lent();
        let Some(text) = painter.text.as_ref() else {
            return Ok(None);
        };
        let boxes = boxes_of(text, self.placeholders)?;
        let sizing = self.effective_sizing(painter);
        let language = self.effective_language(painter);
        let fonts = TextPainter::font_key(self.context);
        let laid_out = painter
            .layout_cache
            .as_ref()
            .filter(|cache| cache.is_shaped_under(&fonts, &sizing, language));
        // The sizes a probe was shaped at stay resolved until its text is prepared again.
        let mut held = None;
        // A label answers for the boxes it fits, and a probe that has its lines for the others.
        // So does one for the sizes the layout does not have of the boxes in the text.
        let is_whole = laid_out
            .is_some_and(|cache| !cache.layout.is_label() && cache.layout.has_the_boxes(&boxes));
        let before = if let Some(cache) = laid_out {
            sizing.retain_resolved(&cache.answers);
            let answers = cache.layout.has_the_boxes(&boxes);
            if let (ProbeLayout::Anywhere, true) = (shaped, answers) {
                return Ok(Some(read(&cache.layout)));
            }
            let mut layout = cache.layout.to_measure();
            if let ProbeLayout::In(shaped) = shaped
                && answers
                && moves_to(&mut layout, shaped)
            {
                return Ok(Some(read(&layout)));
            }
            Some(ReusableShaping::Shaping(layout))
        } else {
            None
        };
        let measured = (!is_whole)
            .then(|| {
                painter
                    .next_shaping
                    .take_measured(&fonts, &sizing, language)
            })
            .flatten();
        let before = if let Some(mut probe) = measured {
            sizing.retain_resolved(&probe.answers);
            let answers = probe.layout.has_the_boxes(&boxes)
                && match shaped {
                    ProbeLayout::Anywhere => true,
                    ProbeLayout::In(shaped) => moves_to(&mut probe.layout, shaped),
                };
            if answers {
                let answer = read(&probe.layout);
                painter.next_shaping.keep(probe);
                return Ok(Some(answer));
            }
            held = Some(probe.answers);
            Some(ReusableShaping::Shaping(probe.layout))
        } else {
            before
        };

        let resolved = prepare(text, boxes, &sizing, self.context.spare_spans())?;
        drop(held);
        let before = before.or_else(|| painter.next_shaping.take(&fonts, &sizing, language));
        let shaped = match shaped {
            ProbeLayout::Anywhere => ShapedBox::UNBOUNDED,
            ProbeLayout::In(shaped) => shaped,
        };
        let spec = painter.paragraph_spec(&resolved, shaped, language);
        let layout = self.context.relayout(&spec, before, Purpose::Measure)?;
        self.context.keep_spans(resolved.spans);
        let answer = read(&layout);
        if !is_whole {
            painter.next_shaping.keep(Box::new(Probe {
                fonts,
                sizing: sizing.0,
                answers: super::sizing::leased(resolved.answers),
                layout,
            }));
        }
        Ok(Some(answer))
    }

    /// The least and the greatest intrinsic width, which the box the text is laid out in does not
    /// change.
    fn widths(&mut self, painter: &TextPainter) -> Result<(f64, f64), TextMeasurementError> {
        let widths = self.probe(
            painter,
            ProbeLayout::Anywhere,
            ParagraphLayout::content_widths,
        )?;
        Ok(widths.unwrap_or_default())
    }

    /// Widest unbreakable content, or the ellipsis where one may be shown and is wider.
    pub fn min_intrinsic_width(
        &mut self,
        painter: &TextPainter,
    ) -> Result<f64, TextMeasurementError> {
        Ok(self.widths(painter)?.0)
    }

    /// Unwrapped content width.
    pub fn max_intrinsic_width(
        &mut self,
        painter: &TextPainter,
    ) -> Result<f64, TextMeasurementError> {
        Ok(self.widths(painter)?.1)
    }

    fn metrics(
        &mut self,
        painter: &TextPainter,
        constraints: TextConstraints,
    ) -> Result<Option<super::LayoutMetrics>, TextMeasurementError> {
        if painter.text.is_none() {
            return Ok(None);
        }
        let shaped = ShapedBox {
            // The box is no wider than its lines ask for, and then as wide as it must be.
            min_width: 0.0,
            ..constraints.shaped()?
        };
        self.probe(painter, ProbeLayout::In(shaped), |layout| {
            TextPainter::metrics_from(&layout.metrics(), constraints.min_width)
        })
    }

    /// Both intrinsic heights use the same resolved paragraph at `width`.
    pub fn intrinsic_height(
        &mut self,
        painter: &TextPainter,
        width: f64,
    ) -> Result<f64, TextMeasurementError> {
        Ok(self
            .metrics(painter, TextConstraints::of_width(0.0, width))?
            .map_or(0.0, |m| m.size.height))
    }

    /// Measure without replacing committed geometry.
    pub fn dry_size(
        &mut self,
        painter: &TextPainter,
        constraints: TextConstraints,
    ) -> Result<Size<f64>, TextMeasurementError> {
        Ok(self
            .metrics(painter, constraints)?
            .map_or(Size::ZERO, |m| m.size))
    }

    /// Read a shaped baseline without replacing committed geometry.
    pub fn dry_baseline(
        &mut self,
        painter: &TextPainter,
        constraints: TextConstraints,
        baseline: TextBaseline,
    ) -> Result<Option<f64>, TextMeasurementError> {
        Ok(self.metrics(painter, constraints)?.map(|m| match baseline {
            TextBaseline::Alphabetic => m.alphabetic_baseline,
            TextBaseline::Ideographic => m.ideographic_baseline,
        }))
    }
}

/// Where a text is laid out to answer a question.
#[derive(Clone, Copy)]
enum ProbeLayout {
    /// Wherever it is: the answer is the same in every box.
    Anywhere,
    /// In this box.
    In(ShapedBox),
}

/// Takes `layout` to `shaped`; `false` where only laying it out tells the lines it has there
/// ([`ReflowOutcome::Unknown`]).
fn moves_to(layout: &mut ParagraphLayout, shaped: ShapedBox) -> bool {
    let ShapedBox {
        min_width,
        max_width,
        max_height,
    } = shaped;
    layout.move_to_box(min_width, max_width, max_height) != ReflowOutcome::Unknown
}

/// The painter's text resolved under `sizing` to be laid out.
fn resolved(
    painter: &TextPainter,
    sizing: &TextSizing,
    boxes: Boxes,
    context: &mut TextContext,
) -> Result<ResolvedText, TextMeasurementError> {
    let text = painter.text.as_ref().ok_or(TextLayoutError::TextNotSet)?;
    painter
        .text_direction
        .ok_or(TextLayoutError::TextDirectionNotSet)?;
    prepare(text, boxes, sizing, context.spare_spans())
}

/// Resolve `text`'s spans and sizes under `sizing`, with `boxes` in it, writing the spans
/// into `spare`, the room an earlier measurement gave back.
pub(super) fn prepare(
    text: &crate::typography::InlineSpan,
    boxes: Boxes,
    sizing: &TextSizing,
    spare: super::measure::AuthoredSpans,
) -> Result<ResolvedText, TextMeasurementError> {
    if let Policy::Linear(factor) = sizing.0
        && (!factor.is_finite() || factor <= 0.0)
    {
        return Err(TextLayoutError::InvalidScale { factor }.into());
    }
    let mut spans = collect_authored_spans(text, spare);
    let mut default_style = text.style().cloned();
    // Validate/flatten all authored inputs before opening the one coherent read.
    let mut inputs: SmallVec<[(TextSizeRequest, TextSizingIntent); INLINE_REQUESTS]> =
        SmallVec::with_capacity(spans.len() + 1);
    inputs.push(authored_request(default_style.as_ref())?);
    for (_, style) in &spans {
        inputs.push(authored_request(style.as_ref())?);
    }
    let requests: SmallVec<[TextSizeRequest; INLINE_REQUESTS]> = inputs
        .iter()
        .filter(|(_, intent)| *intent != TextSizingIntent::Fixed)
        .map(|(request, _)| *request)
        .collect();
    let answers = sizing.resolve_requests(&requests)?;
    // Resolution returns one ordered answer for every non-fixed request.
    // Fixed spans keep their authored sizes without entering native demand.
    let mut sizes: SmallVec<[f64; INLINE_REQUESTS]> = inputs
        .iter()
        .map(|(request, _)| request.size.value())
        .collect();
    for ((_, size), answer) in inputs
        .iter()
        .zip(&mut sizes)
        .filter(|((_, intent), _)| *intent != TextSizingIntent::Fixed)
        .zip(&answers)
    {
        *size = answer.value();
    }
    apply_resolved_style(default_style.as_mut(), inputs[0], sizes[0], sizing);
    for ((_, style), (input, size)) in spans
        .iter_mut()
        .zip(inputs[1..].iter().copied().zip(sizes[1..].iter().copied()))
    {
        apply_resolved_style(style.as_mut(), input, size, sizing);
    }
    Ok(ResolvedText {
        spans,
        inline_boxes: boxes,
        default_style,
        font_size: crate::text_layout::error::font_size(sizes[0])?,
        answers,
    })
}

fn authored_request(
    style: Option<&TextStyle>,
) -> Result<(TextSizeRequest, TextSizingIntent), TextLayoutError> {
    let authored = style
        .and_then(TextStyle::font_size)
        .unwrap_or(DEFAULT_FONT_SIZE);
    let size = TextSize::try_new(authored)
        .map_err(|_| TextLayoutError::InvalidFontSize { size: authored })?;
    let intent = style
        .and_then(TextStyle::sizing)
        .unwrap_or(TextSizingIntent::Profile(TextScaleProfile::Body));
    let profile = match intent {
        TextSizingIntent::Profile(profile) => profile,
        _ => TextScaleProfile::Body,
    };
    Ok((TextSizeRequest { size, profile }, intent))
}

fn apply_resolved_style(
    style: Option<&mut TextStyle>,
    (request, intent): (TextSizeRequest, TextSizingIntent),
    resolved: f64,
    sizing: &TextSizing,
) {
    if let Some(style) = style {
        let mut sized = std::mem::take(style).with_font_size(resolved);
        if let Some(spacing) = sized.letter_spacing() {
            let factor = match (&sizing.0, intent) {
                (_, TextSizingIntent::Fixed) | (Policy::Fixed, _) => 1.0,
                (Policy::Linear(factor), _) => *factor,
                (Policy::Exact(..), _) => resolved / request.size.value(),
            };
            sized = sized.with_letter_spacing(spacing * factor);
        }
        *style = sized;
    }
}
