//! [`TextPainter`]: lays an inline span out against a width constraint,
//! answers size / baseline / caret / hit-test queries on the result, and
//! paints it — the shape a `RenderParagraph` drives.
//!
//! - `measure` — `layout` and the queries over its cached metrics.
//! - `paint` — `paint` and the cursor queries.
//!
//! Every measurement shapes on Parley through the lent
//! [`TextContext`](crate::TextContext): a render object lends its UI runtime's,
//! `paint` records the runs of the layout that measured, and carets,
//! selection, line metrics, hit-testing and word boundaries read that same
//! layout (flui-painting `ARCHITECTURE.md`, mapping decision 15).

use std::num::NonZeroU32;
use std::sync::{Arc, OnceLock};

use crate::typography::{
    Hyphens, IndentedLines, InlineSpan, TextAlign, TextBaseline, TextIndent, TextLanguage,
    TextOverflow, TextStyle, TextWrap, WordBreak,
};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;

use crate::display_list::ShapedParagraph;
use crate::parley_text::{GlyphFills, ParagraphLayout, ReflowOutcome};

mod constraints;
mod decor;
mod decoration;
mod footprint;
mod laid_out;
mod long_text;
mod measure;
mod measurement;
mod paint;
mod placeholders;
mod probe;
mod side_step;
mod sizing;

use placeholders::PlaceholderRects;
use probe::NextShaping;

pub use constraints::TextConstraints;
pub use laid_out::LaidOutText;
pub use long_text::{LineLayouts, LinesMemo, LongTextPainter};
pub use measurement::TextMeasurement;
pub use sizing::{
    RetiredTextSizingCohort, TextMeasurementError, TextPreparationPendingError, TextResolvedSize,
    TextSizing, TextSizingAdmission, TextSizingAdmissionError, TextSizingCohort,
    TextSizingConflict, TextSizingKind, TextSizingSource,
};

/// Default font size when none is specified.
pub(crate) const DEFAULT_FONT_SIZE: f64 = 14.0;

/// What a property change invalidates — the shaped/paint split.
///
/// [`TextPainter::set_text`] diffs the old and new span trees
/// ([`InlineSpan::layout_affecting_eq`]) and reports which half actually
/// changed. A paint-only change KEEPS the shaped layout: metrics, baselines,
/// and cursor geometry stay valid, and the next paint re-emits draw commands
/// at zero reshape cost. Every recolour is one, of the root or of any span: the
/// shaping holds no colour.
///
/// The variants are ordered by severity, so a prop-diff over several
/// properties can fold with `max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each level maps to the render update it needs, and a `_` arm would under-invalidate"
)]
pub enum Invalidation {
    /// Nothing observable changed.
    None,
    /// Only colours, or a field shaping does not read (background, shadows, a
    /// span's link, cursor or semantics label), changed: repaint with the
    /// existing shaped layout.
    Paint,
    /// Glyph geometry changed: re-shape before the next paint.
    Layout,
}

/// A painter that lays out and paints text.
///
/// This is the primary interface for measuring and rendering text in
/// FLUI. Wraps a styled text span and provides layout and painting
/// capabilities.
///
/// # Lifecycle
///
/// 1. Create with [`TextPainter::new`] or builder methods.
/// 2. Set text and configuration.
/// 3. Call [`layout`](TextPainter::layout) to compute metrics.
/// 4. Read metrics like [`width`](TextPainter::width),
///    [`height`](TextPainter::height).
/// 5. Call [`paint`](TextPainter::paint) to render.
#[derive(Debug)]
pub struct TextPainter {
    /// The styled text to paint.
    pub(super) text: Option<InlineSpan>,

    /// How text should be aligned horizontally.
    pub(super) text_align: TextAlign,

    /// The default text direction.
    pub(super) text_direction: Option<TextDirection>,

    /// The language of the text no span names one for.
    pub(super) language: Option<TextLanguage>,

    /// An authored authority replaces presentation inheritance, including fixed.
    pub(super) text_sizing: Option<TextSizing>,
    /// A weight is at most 1000, so what a larger adjustment asks for is within its range.
    pub(super) font_weight_adjustment: i16,

    /// Maximum number of lines before truncation.
    pub(super) max_lines: Option<NonZeroU32>,

    /// Where lines end beside the hard breaks.
    pub(super) wrap: TextWrap,

    /// What is left out where the box is too small, and what stands for it.
    pub(super) overflow: TextOverflow,

    /// Which words a line may end inside of, and whether it shows a hyphen there.
    pub(super) hyphens: Hyphens,

    /// Inside which words of East Asian scripts a line may end.
    pub(super) word_break: WordBreak,

    /// Which lines stand in from the side they start at; how far is the field after it.
    indented: IndentedLines,
    /// In font sizes.
    indent_em: f32,

    /// The layout every query reads, once the text is laid out as it stands.
    pub(super) layout_cache: Option<TextLayoutCache>,

    /// What the next shaping starts from: a text measured before it is laid out, or the buffers of
    /// an outdated layout. A painter holds this or `layout_cache`, not both, unless its text has boxes
    /// and was asked about around others than the layout has, or it is asked
    /// under fonts or a sizing its layout is not of, or in a box its label does not answer for.
    next_shaping: NextShaping,
}

/// Cached layout information.
#[derive(Debug)]
pub(super) struct TextLayoutCache {
    /// The collection the layout was measured on and its generation, so a
    /// layout from another UI runtime's fonts, or from before a registration, is
    /// measured again.
    pub(super) fonts: crate::text_layout::FontsKey,
    /// How its sizes were resolved, without the attempt that asked: only the policy is compared.
    sizing: sizing::Policy,
    /// Live resolved answers remain authoritative after warm-cache eviction.
    pub(super) answers: Box<[TextResolvedSize]>,
    /// The box it is laid out in.
    pub(super) constraints: TextConstraints,
    /// Computed size after layout.
    pub(super) size: Size<f64>,
    /// The paragraph `paint` records, built from the layout that gave `size` the
    /// first time it is painted, so what is painted is, by identity, what was
    /// measured, and a paragraph nobody sees collects no glyph. A span recolour
    /// leaves it to be built again from the same layout and the new colours; a
    /// root-only recolour keeps it.
    pub(super) paragraph: OnceLock<Arc<ShapedParagraph>>,
    /// The layout that measured and painted, which carets, selection, line
    /// metrics, hit-testing and word boundaries read.
    pub(super) layout: ParagraphLayout,
    /// What the current text's spans paint their glyphs with: a paint-only
    /// `set_text` replaces them with the layout kept.
    pub(super) fills: GlyphFills,
    /// The span backgrounds and shadows `paint` records under the paragraph,
    /// for the current text: a paint-only `set_text` replaces them with the
    /// layout kept. `None` when the text paints neither.
    pub(super) decor: Option<Box<decor::SpanDecor>>,
    /// Where the lines have the measured placeholders of the text.
    placeholders: PlaceholderRects,
}

impl TextLayoutCache {
    /// Whether a shaping with `fonts` and `sizing` in `language` would give the glyphs it has.
    pub(super) fn is_shaped_under(
        &self,
        fonts: &crate::text_layout::FontsKey,
        sizing: &TextSizing,
        language: Option<TextLanguage>,
    ) -> bool {
        self.fonts.matches(fonts)
            && self.sizing.matches(sizing)
            && self.layout.language() == language
    }

    /// Takes the box `constraints`, `shaped` as the shaper takes it, where the
    /// layout's own shaping tells the lines it has there, and drops what was
    /// painted of them where one moves. `false` where the text is to be laid
    /// out again.
    pub(super) fn move_to_box(
        &mut self,
        constraints: TextConstraints,
        shaped: constraints::ShapedBox,
    ) -> bool {
        let moved = self
            .layout
            .move_to_box(shaped.min_width, shaped.max_width, shaped.max_height);
        if moved == ReflowOutcome::Unknown {
            return false;
        }
        let metrics = TextPainter::metrics_from(&self.layout.metrics(), constraints.min_width);
        self.constraints = constraints;
        self.size = metrics.size;
        if moved == ReflowOutcome::Lines {
            self.paragraph = OnceLock::new();
            self.placeholders = PlaceholderRects::default();
            if let Some(decor) = &mut self.decor {
                decor.lines_moved();
            }
            // Last, with everything said of the new box: it runs Parley.
            self.layout.place_read_lines();
        }
        true
    }
}

/// What `cell` holds, or what `build` makes where it holds nothing yet.
///
/// The cell is free while `build` runs. Collecting glyphs reports through
/// `tracing`, whose subscriber may paint the same text, and `OnceLock::get_or_init`
/// entered again from its own closure never returns.
fn built_once<T>(cell: &OnceLock<T>, build: impl FnOnce() -> T) -> &T {
    if let Some(held) = cell.get() {
        return held;
    }
    let built = build();
    cell.get_or_init(|| built)
}

/// The box metrics one measurement gives under a pair of width constraints.
pub(super) struct LayoutMetrics {
    pub(super) size: Size<f64>,
    pub(super) alphabetic_baseline: f64,
    pub(super) ideographic_baseline: f64,
}

impl Default for TextPainter {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPainter {
    /// Creates a new text painter with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self {
            text: None,
            text_align: TextAlign::Start,
            text_direction: None,
            language: None,
            text_sizing: None,
            font_weight_adjustment: 0,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indented: IndentedLines::None,
            indent_em: 0.0,
            layout_cache: None,
            next_shaping: NextShaping::default(),
        }
    }

    // ===== Builder API =====

    /// Creates a text painter with the given text span.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<InlineSpan>) -> Self {
        self.set_text(Some(text.into()));
        self
    }

    /// Sets the text direction.
    #[must_use]
    pub fn with_text_direction(mut self, direction: TextDirection) -> Self {
        self.set_text_direction(Some(direction));
        self
    }

    /// Sets the language of the text no span names one for.
    #[must_use]
    pub fn with_language(mut self, language: impl Into<Option<TextLanguage>>) -> Self {
        self.set_language(language.into());
        self
    }

    /// Sets the text alignment.
    #[must_use]
    pub fn with_text_align(mut self, align: TextAlign) -> Self {
        self.set_text_align(align);
        self
    }

    /// Sets the text scale factor.
    #[must_use]
    pub fn with_text_scale_factor(mut self, factor: f64) -> Self {
        self.set_text_scale_factor(factor);
        self
    }

    /// Replace inherited numeric sizing, or restore inheritance with `None`.
    #[must_use]
    pub fn with_text_sizing(mut self, sizing: Option<TextSizing>) -> Self {
        self.set_text_sizing(sizing);
        self
    }

    /// Sets the maximum number of lines; `Some(0)` is no limit, as `None`
    /// is ([`set_max_lines`](Self::set_max_lines)).
    #[must_use]
    pub fn with_max_lines(mut self, max_lines: Option<u32>) -> Self {
        self.set_max_lines(max_lines);
        self
    }

    /// Sets where lines end beside the hard breaks.
    #[must_use]
    pub fn with_wrap(mut self, wrap: TextWrap) -> Self {
        self.set_wrap(wrap);
        self
    }

    /// Sets what is left out where the box is too small, and what stands for it.
    #[must_use]
    pub fn with_overflow(mut self, overflow: TextOverflow) -> Self {
        self.set_overflow(overflow);
        self
    }

    /// Sets which words a line may end inside of, and whether it shows a hyphen there. Unset, it ends
    /// at a soft hyphen (U+00AD), with a hyphen.
    #[must_use]
    pub fn with_hyphens(mut self, hyphens: Hyphens) -> Self {
        self.set_hyphens(hyphens);
        self
    }

    /// Sets inside which words of East Asian scripts a line may end. Unset, inside each.
    #[must_use]
    pub fn with_word_break(mut self, word_break: WordBreak) -> Self {
        self.set_word_break(word_break);
        self
    }

    /// Sets which lines stand in from the side they start at, and how far.
    #[must_use]
    pub fn with_indent(mut self, indent: TextIndent) -> Self {
        self.set_indent(indent);
        self
    }

    // ===== Getters =====

    /// Returns the styled text to paint.
    #[inline]
    #[must_use]
    pub fn text(&self) -> Option<&InlineSpan> {
        self.text.as_ref()
    }

    /// Whether [`layout`](Self::layout) has run and a cached result is
    /// available — guards the methods (paint, baseline, cursor) that
    /// otherwise panic when queried before layout.
    #[inline]
    #[must_use]
    pub fn has_layout(&self) -> bool {
        self.layout_cache.is_some()
    }

    /// Returns a panic-free [`LaidOutText`] witness if [`layout`](Self::layout)
    /// has committed geometry for the current text, or `None` before layout or
    /// after a layout-invalidating edit.
    #[inline]
    #[must_use]
    pub fn as_laid_out(&self) -> Option<LaidOutText<'_>> {
        let (text, cache) = self.text.as_ref().zip(self.layout_cache.as_ref())?;
        Some(LaidOutText {
            painter: self,
            text,
            cache,
        })
    }

    /// Returns the text alignment.
    #[inline]
    #[must_use]
    pub fn text_align(&self) -> TextAlign {
        self.text_align
    }

    /// Returns the text direction.
    #[inline]
    #[must_use]
    pub fn text_direction(&self) -> Option<TextDirection> {
        self.text_direction
    }

    /// The language of the text no span names one for.
    #[inline]
    #[must_use]
    pub fn language(&self) -> Option<TextLanguage> {
        self.language
    }

    /// The legacy authored linear factor; fixed or exact authority reports 1.0.
    #[inline]
    #[must_use]
    pub fn text_scale_factor(&self) -> f64 {
        self.text_sizing
            .as_ref()
            .and_then(TextSizing::linear_factor)
            .unwrap_or(1.0)
    }

    /// The authored authority override; absent values inherit at measurement.
    #[must_use]
    pub fn text_sizing(&self) -> Option<&TextSizing> {
        self.text_sizing.as_ref()
    }

    /// Returns the maximum number of lines.
    #[inline]
    #[must_use]
    pub fn max_lines(&self) -> Option<u32> {
        self.max_lines.map(NonZeroU32::get)
    }

    /// Where lines end beside the hard breaks.
    #[inline]
    #[must_use]
    pub fn wrap(&self) -> TextWrap {
        self.wrap
    }

    /// What is left out where the box is too small, and what stands for it.
    #[inline]
    #[must_use]
    pub fn overflow(&self) -> TextOverflow {
        self.overflow
    }

    /// Which words a line may end inside of, and whether it shows a hyphen there.
    #[inline]
    #[must_use]
    pub fn hyphens(&self) -> Hyphens {
        self.hyphens
    }

    /// Inside which words of East Asian scripts a line may end.
    #[inline]
    #[must_use]
    pub fn word_break(&self) -> WordBreak {
        self.word_break
    }

    /// Which lines stand in from the side they start at, and how far.
    #[inline]
    #[must_use]
    pub fn indent(&self) -> TextIndent {
        self.indented.by(self.indent_em)
    }

    // ===== Setters =====

    /// Sets the text to paint and reports what the change invalidates.
    ///
    /// The shaped/paint split: when the new span tree differs only in
    /// colours or in fields shaping does not read (background, shadows,
    /// links, cursors, semantics labels), the shaped layout is KEPT: size,
    /// baselines, and cursor geometry remain valid, and the next
    /// [`paint`](TextPainter::paint) emits the new attributes with zero
    /// reshape cost. A root-only recolour keeps the painted paragraph
    /// itself (the same `Arc`); a span recolour rebuilds it from the kept
    /// layout (ADR-0065). A layout-affecting change
    /// (text content, font selection, sizes, spacing) drops the cache, and
    /// only then must [`layout`](TextPainter::layout) run again before
    /// painting. The caller (a render object) routes the returned
    /// [`Invalidation`] to its mark-needs-layout / mark-needs-paint decision.
    pub fn set_text(&mut self, text: Option<InlineSpan>) -> Invalidation {
        if self.text == text {
            return Invalidation::None;
        }
        let paints_alone = match (&self.text, &text) {
            (Some(old), Some(new)) => old.layout_affecting_eq(new).then_some(new),
            // Text that appears or goes is laid out.
            _ => None,
        };
        let invalidation = if let Some(new) = paints_alone {
            let authored = measure::authored_styles(new);
            let styles = authored.iter().map(Option::as_ref);
            let ellipsis = self.ellipsis_style(new.style());
            if let Some(cache) = &mut self.layout_cache {
                let fills = GlyphFills::of(new);
                // The painting stands while its spans' fills do beside the one it is
                // drawn with.
                if cache.fills != fills {
                    cache.fills = fills;
                    cache.paragraph = OnceLock::new();
                }
                cache.decor = decor::SpanDecor::of(styles, ellipsis);
            }
            Invalidation::Paint
        } else {
            Invalidation::Layout
        };
        self.text = text;
        if invalidation == Invalidation::Layout {
            self.mark_needs_layout();
        }
        invalidation
    }

    /// Sets the text alignment.
    ///
    /// Alignment changes per-line positions and justification advances in the
    /// cached paragraph, so the next layout rebuilds its paint and caret data.
    pub fn set_text_align(&mut self, align: TextAlign) -> Invalidation {
        if self.text_align == align {
            return Invalidation::None;
        }
        self.text_align = align;
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets the language of the text no span names one for, which picks the glyph forms of its
    /// font and the faces of its Han characters (ADR-0574).
    pub fn set_language(&mut self, language: Option<TextLanguage>) -> Invalidation {
        if self.language == language {
            return Invalidation::None;
        }
        self.language = language;
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets the text direction.
    pub fn set_text_direction(&mut self, direction: Option<TextDirection>) {
        if self.text_direction != direction {
            self.text_direction = direction;
            self.mark_needs_layout();
        }
    }

    /// Sets the text scale factor.
    pub fn set_text_scale_factor(&mut self, factor: f64) {
        self.set_text_sizing(Some(TextSizing::linear_unchecked(factor)));
    }

    /// Replace inherited numeric sizing, or restore inheritance with `None`.
    pub fn set_text_sizing(&mut self, sizing: Option<TextSizing>) {
        let changed = self.text_sizing != sizing;
        // Same-capture attempt views change ownership, not glyph geometry.
        self.text_sizing = sizing;
        if changed {
            self.mark_needs_layout();
        }
    }

    /// Changes the resolved weight policy and discards the previous layout.
    pub fn set_font_weight_adjustment(&mut self, adjustment: i32) {
        let most = if adjustment < 0 { i16::MIN } else { i16::MAX };
        let adjustment = i16::try_from(adjustment).unwrap_or(most);
        if self.font_weight_adjustment != adjustment {
            self.font_weight_adjustment = adjustment;
            self.mark_needs_layout();
        }
    }

    /// The signed adjustment used to resolve authored weights for shaping.
    #[must_use]
    pub fn font_weight_adjustment(&self) -> i32 {
        i32::from(self.font_weight_adjustment)
    }

    /// Sets the maximum number of lines.
    ///
    /// `Some(0)` is no limit, as `None` is, and reads back as `None`: a
    /// paragraph that kept no line would measure empty while painting every
    /// line, so zero never reaches either shaper.
    pub fn set_max_lines(&mut self, max_lines: Option<u32>) {
        let max_lines = max_lines.and_then(NonZeroU32::new);
        if self.max_lines != max_lines {
            self.max_lines = max_lines;
            self.mark_needs_layout();
        }
    }

    /// Sets where lines end beside the hard breaks.
    pub fn set_wrap(&mut self, wrap: TextWrap) -> Invalidation {
        if self.wrap == wrap {
            return Invalidation::None;
        }
        self.wrap = wrap;
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets what is left out where the box is too small, and what stands for it.
    ///
    /// `Visible` and `Clip` lay a text out alike: whoever paints it clips it to its
    /// box.
    pub fn set_overflow(&mut self, overflow: TextOverflow) -> Invalidation {
        if self.overflow == overflow {
            return Invalidation::None;
        }
        let laid_out_alike = !self.overflow.is_ellipsis() && !overflow.is_ellipsis();
        self.overflow = overflow;
        if laid_out_alike {
            return Invalidation::Paint;
        }
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets which words a line may end inside of, and whether it shows a hyphen there. It ends at none
    /// whose hyphen has no room in the box.
    pub fn set_hyphens(&mut self, hyphens: Hyphens) -> Invalidation {
        if self.hyphens == hyphens {
            return Invalidation::None;
        }
        self.hyphens = hyphens;
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets inside which words of East Asian scripts a line may end.
    pub fn set_word_break(&mut self, word_break: WordBreak) -> Invalidation {
        if self.word_break == word_break {
            return Invalidation::None;
        }
        self.word_break = word_break;
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// Sets which lines stand in from the side they start at, and how far.
    pub fn set_indent(&mut self, indent: TextIndent) -> Invalidation {
        if self.indent() == indent {
            return Invalidation::None;
        }
        (self.indented, self.indent_em) = IndentedLines::of(indent);
        self.mark_needs_layout();
        Invalidation::Layout
    }

    /// The style an ellipsis paints with, `root`, the text's own, where one may stand for
    /// some of the text; nothing where none may.
    fn ellipsis_style<'a>(
        &self,
        root: Option<&'a TextStyle>,
    ) -> impl Iterator<Item = Option<&'a TextStyle>> + Clone + use<'a> {
        self.overflow.is_ellipsis().then_some(root).into_iter()
    }

    // ===== Lifecycle =====

    /// Invalidates the layout cache.
    ///
    /// The dropped layout's buffers are kept for the next shaping to build
    /// into, so a painter whose text changes reshapes without reallocating
    /// them.
    pub fn mark_needs_layout(&mut self) {
        // Both are taken out before either goes, so nothing of the old text is left to answer for the new.
        let (cache, start) = (
            self.layout_cache.take(),
            std::mem::take(&mut self.next_shaping),
        );
        self.next_shaping = match cache {
            Some(cache) => NextShaping::of_buffers(cache.layout),
            None => start.outdated(),
        };
    }
}
