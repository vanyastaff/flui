//! What a paragraph is laid out from: its request, what the request implies for the lines, and
//! which requests are refused.

use flui_foundation::TextDirection;
use smallvec::SmallVec;

use super::shaper::shaped_size;
use super::shifted::shift_of;
use crate::parley_text::indent::Indent;
use crate::parley_text::inline_box::{self, InlineBoxSpec};
use crate::text_boundaries::is_line_break;
use crate::text_layout::TextLayoutError;
use crate::typography::{
    BaselineShift, Hyphens, SharedText, TextAlign, TextIndent, TextLanguage, TextOverflow,
    TextStyle, TextWrap, WordBreak,
};

/// What one paragraph is shaped from.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ParagraphSpec<'a> {
    /// The styled spans, in order; their texts concatenate to the paragraph.
    /// Each span's style is already merged over its ancestors'.
    pub spans: &'a [(SharedText, Option<TextStyle>)],
    /// The boxes the text holds, in text order: each stands at a U+FFFC of a span, which has the
    /// style it is aligned against.
    pub inline_boxes: &'a [InlineBoxSpec],
    /// The style applied where a span sets nothing of its own.
    pub default_style: Option<&'a TextStyle>,
    /// The paragraph's font size, in logical pixels.
    pub font_size: f32,
    /// Signed adjustment after style inheritance; zero preserves authored
    /// weights and axes. Adjusted requested weights are bounded to 1..1000.
    pub font_weight_adjustment: i32,
    /// The width lines break at; `None` breaks only at hard breaks.
    pub max_width: Option<f32>,
    /// Minimum allocated width, independent of the line-breaking cap.
    pub min_width: f32,
    /// Per-line alignment inside the allocated paragraph box.
    pub text_align: TextAlign,
    /// The line height in logical pixels; `None` is `1.2 ×` each run's own
    /// font size, so a larger span grows its line box.
    pub line_height: Option<f32>,
    /// The paragraph's bidi base direction, and the side Start/End alignment
    /// resolves to (mapping decision 12).
    pub direction: TextDirection,
    /// The language of the text no style names one for.
    pub language: Option<TextLanguage>,
    /// The lines the paragraph keeps; `None` or `Some(0)` keeps every line.
    /// Lines past it are dropped, and the metrics report `truncated`.
    pub max_lines: Option<usize>,
    /// Where lines end beside the hard breaks: whether `max_width` ends them, and how.
    pub wrap: TextWrap,
    /// What is left out where the box is too narrow for a line or too low for
    /// one more, and what stands for it. The kept lines run past the box under
    /// `Visible` and `Clip` alike: whoever paints the paragraph clips it.
    pub overflow: TextOverflow,
    /// Which words a line may end inside of, and whether it shows a hyphen there.
    pub hyphens: Hyphens,
    /// Inside which words of East Asian scripts a line may end.
    pub word_break: WordBreak,
    /// Which lines stand in from the side they start at, and how far.
    pub indent: TextIndent,
    /// The greatest height of the box, in logical pixels, which an ellipsis
    /// keeps as many lines as end within, one at least; `None` or an infinite one is no limit.
    pub max_height: Option<f32>,
}

impl<'a> ParagraphSpec<'a> {
    /// The paragraph of `spans`, drawn at `font_size` where a span names no size, in a box with no
    /// limits: every line is kept, and starts at the side `direction` says.
    #[must_use]
    pub const fn new(
        spans: &'a [(SharedText, Option<TextStyle>)],
        font_size: f32,
        direction: TextDirection,
    ) -> Self {
        Self {
            spans,
            inline_boxes: &[],
            default_style: None,
            font_size,
            font_weight_adjustment: 0,
            max_width: None,
            min_width: 0.0,
            text_align: TextAlign::Start,
            line_height: None,
            direction,
            language: None,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        }
    }

    /// Sets [`Self::inline_boxes`].
    #[must_use]
    pub fn inline_boxes(mut self, inline_boxes: &'a [InlineBoxSpec]) -> Self {
        self.inline_boxes = inline_boxes;
        self
    }

    /// Sets [`Self::default_style`].
    #[must_use]
    pub fn default_style(mut self, default_style: impl Into<Option<&'a TextStyle>>) -> Self {
        self.default_style = default_style.into();
        self
    }

    /// Sets [`Self::font_weight_adjustment`].
    #[must_use]
    pub fn font_weight_adjustment(mut self, font_weight_adjustment: i32) -> Self {
        self.font_weight_adjustment = font_weight_adjustment;
        self
    }

    /// Sets [`Self::max_width`].
    #[must_use]
    pub fn max_width(mut self, max_width: impl Into<Option<f32>>) -> Self {
        self.max_width = max_width.into();
        self
    }

    /// Sets [`Self::min_width`].
    #[must_use]
    pub fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width;
        self
    }

    /// Sets [`Self::text_align`].
    #[must_use]
    pub fn text_align(mut self, text_align: TextAlign) -> Self {
        self.text_align = text_align;
        self
    }

    /// Sets [`Self::line_height`].
    #[must_use]
    pub fn line_height(mut self, line_height: impl Into<Option<f32>>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Sets [`Self::language`].
    #[must_use]
    pub fn language(mut self, language: impl Into<Option<TextLanguage>>) -> Self {
        self.language = language.into();
        self
    }

    /// Sets [`Self::max_lines`].
    #[must_use]
    pub fn max_lines(mut self, max_lines: impl Into<Option<usize>>) -> Self {
        self.max_lines = max_lines.into();
        self
    }

    /// Sets [`Self::wrap`].
    #[must_use]
    pub fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// Sets [`Self::overflow`].
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Sets [`Self::hyphens`].
    #[must_use]
    pub fn hyphens(mut self, hyphens: Hyphens) -> Self {
        self.hyphens = hyphens;
        self
    }

    /// Sets [`Self::word_break`].
    #[must_use]
    pub fn word_break(mut self, word_break: WordBreak) -> Self {
        self.word_break = word_break;
        self
    }

    /// Sets [`Self::indent`].
    #[must_use]
    pub fn indent(mut self, indent: TextIndent) -> Self {
        self.indent = indent;
        self
    }

    /// Sets [`Self::max_height`].
    #[must_use]
    pub fn max_height(mut self, max_height: impl Into<Option<f32>>) -> Self {
        self.max_height = max_height.into();
        self
    }
}

impl ParagraphSpec<'_> {
    /// Whether only a hard break ends a line, whatever the box: such a line is never broken at a
    /// width, only cut to it.
    pub(super) fn ends_lines_at_breaks_alone(&self) -> bool {
        !self.wrap.wraps() || (self.overflow.is_ellipsis() && self.max_lines == Some(1))
    }

    /// The width the lines of a new shaping are broken at: none for lines that are cut, which
    /// what they are made of is read from first.
    pub(super) fn shaped_width(&self) -> Option<f32> {
        self.max_width
            .filter(|_| !self.overflow.is_ellipsis() && !self.ends_lines_at_breaks_alone())
    }

    /// Whether the height of the box says how many lines are kept.
    pub(super) fn reads_height(&self) -> bool {
        self.overflow.is_ellipsis()
            && self.max_lines != Some(1)
            && (self.wrap.wraps()
                || self
                    .spans
                    .iter()
                    .any(|(text, _)| text.contains(is_line_break)))
    }

    /// The same paragraph, with no height where it reads none: one cached layout answers for
    /// every height of its box.
    pub(super) fn in_the_height_it_reads(&self) -> Self {
        Self {
            max_height: self
                .max_height
                .filter(|height| height.is_finite() && self.reads_height()),
            ..*self
        }
    }
}

/// Whether no span of `paragraph` gives the line it is on a box of its own but by the
/// font of its glyphs: they set one line height, and one that holds hard breaks alone,
/// which have no glyph, is laid out as the nearest one before it that has some or as any
/// after it.
pub(super) fn set_one_line_box(paragraph: &ParagraphSpec<'_>) -> bool {
    let height = |style: Option<&TextStyle>| {
        let of = |style: Option<&TextStyle>| style.and_then(TextStyle::height);
        of(style).or_else(|| of(paragraph.default_style))
    };
    if off_the_baseline(paragraph) {
        return false;
    }
    let laid_out_alike = |one: Option<&TextStyle>, other: Option<&TextStyle>| match (one, other) {
        (Some(one), Some(other)) => one.layout_affecting_eq(other),
        (one, other) => one.is_none() && other.is_none(),
    };
    let mut spans = paragraph
        .spans
        .iter()
        .filter(|(text, _)| !text.is_empty())
        .map(|(text, style)| (text.as_str(), style.as_ref()))
        .peekable();
    let set = spans.peek().map(|&(_, style)| height(style));
    let mut before = None;
    // Breaks alone, not as what has glyphs before them.
    let mut breaks: SmallVec<[Option<&TextStyle>; 2]> = SmallVec::new();
    for (text, style) in spans {
        if Some(height(style)) != set {
            return false;
        }
        if text.chars().all(is_line_break) {
            if !before.is_some_and(|before| laid_out_alike(before, style)) {
                breaks.push(style);
            }
        } else {
            breaks.retain(|broken| !laid_out_alike(*broken, style));
            before = Some(style);
        }
    }
    breaks.is_empty()
}

/// Whether some of `paragraph` stands off the baseline of its line.
fn off_the_baseline(paragraph: &ParagraphSpec<'_>) -> bool {
    let is_off = |style: Option<&TextStyle>| shift_of(style, paragraph.default_style).is_some();
    paragraph
        .spans
        .iter()
        .any(|(_, style)| is_off(style.as_ref()))
}

/// Whether some of `paragraph` is set closer than its font sets it.
pub(super) fn sets_closer(paragraph: &ParagraphSpec<'_>) -> bool {
    let closer = |style: &TextStyle| {
        [style.letter_spacing(), style.word_spacing()]
            .into_iter()
            .flatten()
            .any(|spacing| spacing < 0.0)
    };
    let of_spans = paragraph
        .spans
        .iter()
        .filter_map(|(_, style)| style.as_ref());
    paragraph
        .default_style
        .into_iter()
        .chain(of_spans)
        .any(closer)
}

pub(super) fn validate_request(paragraph: &ParagraphSpec<'_>) -> Result<(), TextLayoutError> {
    inline_box::validate(paragraph.inline_boxes, paragraph.spans)?;
    crate::text_layout::error::font_size(f64::from(paragraph.font_size))?;
    crate::text_layout::error::width(f64::from(paragraph.min_width))?;
    if let Some(width) = paragraph.max_width {
        crate::text_layout::error::width(f64::from(width))?;
    }
    let default_height = paragraph.line_height.unwrap_or(paragraph.font_size * 1.2);
    if !default_height.is_finite() || default_height < 0.0 {
        return Err(TextLayoutError::InvalidLineHeight {
            height: f64::from(default_height),
        });
    }
    let default_size = paragraph
        .default_style
        .and_then(TextStyle::font_size)
        .unwrap_or(f64::from(paragraph.font_size));
    for style in paragraph.default_style.into_iter().chain(
        paragraph
            .spans
            .iter()
            .filter_map(|(_, style)| style.as_ref()),
    ) {
        let size = crate::text_layout::error::font_size(style.font_size().unwrap_or(default_size))?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "check the backend representation"
        )]
        if let Some(height) = style.height() {
            let relative = height as f32;
            let resolved = relative * size;
            if relative < 0.0 || !relative.is_finite() || !resolved.is_finite() {
                return Err(TextLayoutError::InvalidLineHeight { height });
            }
        } else if paragraph.line_height.is_none() && !(size * 1.2).is_finite() {
            return Err(TextLayoutError::InvalidLineHeight {
                height: f64::from(size * 1.2),
            });
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "check the backend representation"
        )]
        if let Some(BaselineShift::Em(shift)) = shift_of(Some(style), paragraph.default_style)
            && !(shift as f32 * size).is_finite()
        {
            return Err(TextLayoutError::InvalidBaselineShift { shift });
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "check the backend representation"
        )]
        for spacing in [style.letter_spacing(), style.word_spacing()]
            .into_iter()
            .flatten()
        {
            if !(spacing as f32).is_finite() {
                return Err(TextLayoutError::InvalidSpacing { spacing });
            }
        }
    }
    // After the sizes it is measured in.
    if !Indent::of(paragraph, shaped_size(None, paragraph)).is_valid() {
        return Err(TextLayoutError::InvalidIndent {
            indent: f64::from(paragraph.indent.em()),
        });
    }
    Ok(())
}
