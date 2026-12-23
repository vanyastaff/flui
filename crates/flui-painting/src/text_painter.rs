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

use std::sync::{Arc, OnceLock};

use crate::typography::{InlineSpan, TextAlign, TextBaseline};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;

use crate::display_list::ShapedParagraph;
use crate::parley_text::{Moved, ParagraphLayout};

mod decor;
mod decoration;
mod footprint;
mod long_text;
mod measure;
mod measurement;
mod paint;
mod sizing;

pub use long_text::{LineLayouts, LongTextPainter};
pub use measurement::TextMeasurement;
pub use sizing::{
    RetiredTextSizingCohort, TextMeasurementError, TextPreparationPendingError, TextResolvedSize,
    TextSizing, TextSizingAdmission, TextSizingAdmissionError, TextSizingCohort,
    TextSizingConflict, TextSizingSource,
};

/// Default font size when none is specified.
pub(crate) const DEFAULT_FONT_SIZE: f64 = 14.0;

/// What a property change invalidates — the shaped/paint split.
///
/// [`TextPainter::set_text`] diffs the old and new span trees
/// ([`InlineSpan::layout_affecting_eq`] and the span colours the shaped runs
/// carry) and reports which half actually changed. A paint-only change KEEPS
/// the shaped layout: metrics, baselines, and cursor geometry stay valid, and
/// the next paint re-emits draw commands at zero reshape cost. Root and span
/// recolours are paint-only; the exception is a recolour that splits a glyph
/// run (two adjacent spans of one colour given different colours), which
/// reports [`Invalidation::Layout`].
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
    /// Only colours that keep every glyph run, or a field shaping does not
    /// read (background, shadows, a span's link, cursor or semantics label),
    /// changed: repaint with the existing shaped layout.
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

    /// An authored authority replaces presentation inheritance, including fixed.
    pub(super) text_sizing: Option<TextSizing>,
    pub(super) font_weight_adjustment: i32,

    /// Maximum number of lines before truncation.
    pub(super) max_lines: Option<u32>,

    /// Ellipsis string for overflow.
    pub(super) ellipsis: Option<String>,

    /// Cached layout result, or the buffers of the one an invalidation dropped.
    pub(super) layout_cache: LayoutSlot,
}

/// A painter's one layout slot: the cached layout, or the buffers of the one
/// an invalidation dropped.
///
/// An invalidation keeps only the dropped layout's buffers, in the same slot:
/// the next layout hands them to the shaping to build into, so a painter
/// whose text changes reshapes without reallocating them, and a painter holds
/// room for one layout, not two.
#[derive(Debug, Default)]
pub(super) enum LayoutSlot {
    /// Never laid out, or the dropped layout's buffers were handed on.
    #[default]
    Empty,
    /// The layout every query reads.
    Current(TextLayoutCache),
    /// Invalidated: the dropped layout, kept for its buffers; no query reads it.
    Stale(ParagraphLayout),
    /// Laid out at other widths than the next layout's, every other input
    /// unchanged: the dropped layout, whose shaping the next layout breaks
    /// into lines again; no query reads it.
    Resized(ParagraphLayout),
}

/// What a dropped layout gives the next one.
pub(super) enum Dropped {
    /// Its buffers, to shape into.
    Buffers(ParagraphLayout),
    /// Its shaping, of the text and styles the next layout lays out, to break
    /// into lines at the new widths.
    Shaping(ParagraphLayout),
}

impl LayoutSlot {
    /// The current layout, if the painter has one.
    pub(super) fn current(&self) -> Option<&TextLayoutCache> {
        match self {
            Self::Current(cache) => Some(cache),
            Self::Empty | Self::Stale(_) | Self::Resized(_) => None,
        }
    }

    /// The current layout, mutably.
    pub(super) fn current_mut(&mut self) -> Option<&mut TextLayoutCache> {
        match self {
            Self::Current(cache) => Some(cache),
            Self::Empty | Self::Stale(_) | Self::Resized(_) => None,
        }
    }

    /// Drops the current layout and keeps its buffers; the rest of the cache
    /// (its paragraph, decor and answers) goes now. A layout kept for a new
    /// width is kept only for its buffers from now on: what it shaped may no
    /// longer be what the next layout lays out.
    fn invalidate(&mut self) {
        if matches!(self, Self::Empty | Self::Stale(_)) {
            return;
        }
        if let Self::Current(TextLayoutCache { layout, .. }) | Self::Resized(layout) =
            std::mem::take(self)
        {
            *self = Self::Stale(layout);
        }
    }

    /// Drops the current layout for one at other widths, keeping its
    /// shaping for the next layout to break into lines again. The caller
    /// asserts that nothing else the layout depends on has changed: the
    /// text, styles and settings, the fonts and the sizing.
    pub(super) fn resize(&mut self) {
        if let Self::Current(_) = self
            && let Self::Current(cache) = std::mem::take(self)
        {
            *self = Self::Resized(cache.layout);
        }
    }

    /// Whatever layout the slot holds, for the next layout to start from,
    /// leaving the slot empty: its shaping after a resize, else its buffers;
    /// `None` when the slot holds none.
    pub(super) fn take_dropped(&mut self) -> Option<Dropped> {
        match std::mem::take(self) {
            Self::Empty => None,
            Self::Current(TextLayoutCache { layout, .. }) | Self::Stale(layout) => {
                Some(Dropped::Buffers(layout))
            }
            Self::Resized(layout) => Some(Dropped::Shaping(layout)),
        }
    }
}

/// Cached layout information.
#[derive(Debug)]
pub(super) struct TextLayoutCache {
    /// The collection the layout was measured on and its generation, so a
    /// layout from another UI runtime's fonts, or from before a registration, is
    /// measured again.
    pub(super) fonts: crate::text_layout::FontsKey,
    pub(super) sizing: TextSizing,
    /// Live resolved answers remain authoritative after warm-cache eviction.
    pub(super) answers: Box<[TextResolvedSize]>,
    /// The min width constraint used for layout.
    pub(super) min_width: f64,
    /// The max width constraint used for layout.
    pub(super) max_width: f64,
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
    /// The span backgrounds and shadows `paint` records under the paragraph,
    /// for the current text: a paint-only `set_text` replaces them with the
    /// layout kept. `None` when the text paints neither.
    pub(super) decor: Option<Box<decor::SpanDecor>>,

    /// Precomputed min intrinsic width (narrowest unbreakable run).
    /// Computed once during `layout()` — O(1) access for intrinsics queries.
    /// Parley-inspired: shape-once, query-many.
    pub(super) min_intrinsic_width: f64,
    /// Precomputed max intrinsic width (single-line width).
    /// Computed once during `layout()` — O(1) access for intrinsics queries.
    pub(super) max_intrinsic_width: f64,
}

impl TextLayoutCache {
    /// Takes the widths `min_width` and `max_width`, `shaped` as the shaper
    /// takes them, where the layout's own shaping tells the lines they have. What
    /// was painted of the lines goes with them where one moves; the intrinsic
    /// widths stay. `false` where the text is to be laid out again
    /// ([`LayoutSlot::resize`]).
    pub(super) fn move_to_widths(
        &mut self,
        (min_width, max_width): (f64, f64),
        shaped: (f32, Option<f32>),
    ) -> bool {
        let moved = self.layout.move_to_widths(shaped.0, shaped.1);
        if moved == Moved::Unknown {
            return false;
        }
        let metrics = TextPainter::metrics_from(&self.layout.metrics(), min_width);
        self.min_width = min_width;
        self.max_width = max_width;
        self.size = metrics.size;
        if moved == Moved::Lines {
            self.paragraph = OnceLock::new();
            if let Some(decor) = &mut self.decor {
                decor.lines_moved();
            }
            // Last, with everything said of the new widths: it runs Parley.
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
            text_sizing: None,
            font_weight_adjustment: 0,
            max_lines: None,
            ellipsis: None,
            layout_cache: LayoutSlot::Empty,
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

    /// Sets the ellipsis string.
    #[must_use]
    pub fn with_ellipsis(mut self, ellipsis: Option<String>) -> Self {
        self.set_ellipsis(ellipsis);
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
        self.layout_cache.current().is_some()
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
        self.max_lines
    }

    /// Returns the ellipsis string.
    #[inline]
    #[must_use]
    pub fn ellipsis(&self) -> Option<&str> {
        self.ellipsis.as_deref()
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
    /// layout (ADR-0065). The one paint-only change that shapes again is a
    /// recolour that gives two adjacent spans of one colour different
    /// colours, which splits their glyph run. A layout-affecting change
    /// (text content, font selection, sizes, spacing) drops the cache, and
    /// only then must [`layout`](TextPainter::layout) run again before
    /// painting. The caller (a render object) routes the returned
    /// [`Invalidation`] to its mark-needs-layout / mark-needs-paint decision.
    pub fn set_text(&mut self, text: Option<InlineSpan>) -> Invalidation {
        if self.text == text {
            return Invalidation::None;
        }
        let recolor = match (&self.text, &text) {
            (Some(old), Some(new)) if old.layout_affecting_eq(new) => {
                let styles = measure::authored_styles(new);
                let root = new.style().and_then(crate::text_layout::paint_color);
                let colors = Self::paint_colors_of(new, &styles);
                let old_root = old.style().and_then(crate::text_layout::paint_color);
                // The cached paragraph paints each span in its own colour or,
                // where that is the root's, in the command's: it already
                // paints `new` when the colours agree relative to each root.
                let painted =
                    Self::paint_alike(&Self::span_paint_colors(old), old_root, &colors, root);
                let decor = decor::SpanDecor::of(styles.iter().map(Option::as_ref));
                Some((colors, painted, decor))
            }
            // Appearing/disappearing text, or new geometry, is a layout change.
            _ => None,
        };
        let invalidation = match (recolor, self.layout_cache.current_mut()) {
            (Some((colors, painted, decor)), Some(cache)) => {
                if cache.layout.recolor(&colors) {
                    if !painted {
                        cache.paragraph = OnceLock::new();
                    }
                    cache.decor = decor;
                    Invalidation::Paint
                } else {
                    // Spans that shared a paint run now differ: only a new
                    // layout splits the run.
                    Invalidation::Layout
                }
            }
            (Some((_, true, _)), None) => Invalidation::Paint,
            _ => Invalidation::Layout,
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
        if self.font_weight_adjustment != adjustment {
            self.font_weight_adjustment = adjustment;
            self.mark_needs_layout();
        }
    }

    /// The signed adjustment used to resolve authored weights for shaping.
    #[must_use]
    pub const fn font_weight_adjustment(&self) -> i32 {
        self.font_weight_adjustment
    }

    /// Sets the maximum number of lines.
    ///
    /// `Some(0)` is no limit, as `None` is, and reads back as `None`: a
    /// paragraph that kept no line would measure empty while painting every
    /// line, so zero never reaches either shaper.
    pub fn set_max_lines(&mut self, max_lines: Option<u32>) {
        let max_lines = max_lines.filter(|&lines| lines > 0);
        if self.max_lines != max_lines {
            self.max_lines = max_lines;
            self.mark_needs_layout();
        }
    }

    /// Sets the ellipsis string.
    pub fn set_ellipsis(&mut self, ellipsis: Option<String>) {
        if self.ellipsis != ellipsis {
            self.ellipsis = ellipsis;
            self.mark_needs_layout();
        }
    }

    // ===== Lifecycle =====

    /// Invalidates the layout cache.
    ///
    /// The dropped layout's buffers are kept for the next layout to build
    /// into, so a painter whose text changes reshapes without reallocating
    /// them.
    pub fn mark_needs_layout(&mut self) {
        self.layout_cache.invalidate();
    }
}
