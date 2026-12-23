//! `TextPainter` layout and measurement: `layout`, the cached metrics it
//! produces, and the size / baseline / overflow queries over them.

use std::sync::OnceLock;

use smallvec::SmallVec;

use crate::typography::{InlineSpan, TextStyle};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;

use super::constraints::ShapedBox;
use super::decor::SpanDecor;
use super::{
    Dropped, LayoutMetrics, LayoutSlot, TextBaseline, TextConstraints, TextLayoutCache, TextPainter,
};
use crate::text_layout::{FontsKey, TextContext, TextLayoutError, TextLayoutResult};

impl TextPainter {
    /// What a cached layout was taken against: `text_ctx`'s collection and
    /// its generation, which shaped it.
    pub(super) fn font_key(text_ctx: &TextContext) -> FontsKey {
        text_ctx.fonts().key()
    }

    /// Computes the text layout within the given width constraints, in a box of any height
    /// ([`TextMeasurement::layout`](super::TextMeasurement::layout) takes one), measuring
    /// through `text_ctx`.
    ///
    /// A cached layout is kept while the constraints and `text_ctx`'s
    /// collection and generation are unchanged; a context over another
    /// collection, or a face registered since, shapes again.
    ///
    /// A failed layout discards the current cache; it cannot publish geometry
    /// from a previous request as the result of this one.
    pub fn layout(
        &mut self,
        text_ctx: &mut TextContext,
        min_width: f64,
        max_width: f64,
    ) -> Result<(), super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed())
            .layout(self, TextConstraints::of_width(min_width, max_width))
    }

    pub(super) fn commit_layout(
        &mut self,
        text_ctx: &mut TextContext,
        resolved: ResolvedText,
        constraints: TextConstraints,
        shaped: ShapedBox,
        sizing: super::TextSizing,
    ) -> Result<(), TextLayoutError> {
        let fonts = Self::font_key(text_ctx);
        let before = match self.layout_cache.take_dropped() {
            Some(Dropped::Shaping(layout)) => Some(layout),
            Some(Dropped::Buffers(layout)) => {
                text_ctx.recycle(layout);
                None
            }
            None => None,
        };

        let spec = self.paragraph_spec(&resolved, shaped);
        let layout = text_ctx.relayout(&spec, before)?;
        let metrics = Self::metrics_from(&layout.metrics(), constraints.min_width);
        let decor = SpanDecor::of(
            resolved.spans.iter().map(|(_, style)| style.as_ref()),
            self.ellipsis_style(resolved.default_style.as_ref()),
        );

        self.layout_cache = LayoutSlot::Current(TextLayoutCache {
            fonts,
            sizing,
            answers: super::sizing::leased(resolved.answers),
            constraints,
            size: metrics.size,
            paragraph: OnceLock::new(),
            layout,
            decor,
        });
        text_ctx.keep_spans(resolved.spans);
        Ok(())
    }

    /// The colour each span `text` is shaped from paints with, in shaping
    /// order: what a layout of `text` holds as its run colours
    /// (`crate::parley_text::span_paint_color` over the spans
    /// [`collect_authored_spans`] gives, the root's style the default).
    pub(super) fn span_paint_colors(text: &InlineSpan) -> SpanColors {
        Self::paint_colors_of(text, &authored_styles(text))
    }

    /// [`Self::span_paint_colors`] over `styles`, the styles
    /// [`authored_styles`] gives for `text`.
    pub(super) fn paint_colors_of(
        text: &InlineSpan,
        styles: &[Option<crate::typography::TextStyle>],
    ) -> SpanColors {
        let root = text.style();
        styles
            .iter()
            .map(|style| crate::parley_text::span_paint_color(style.as_ref(), root))
            .collect::<SpanColors>()
    }

    /// Whether span colours `colors` over a root colour `root` paint alike
    /// with `other` over `other_root`, compared relative to each root: a
    /// span painted in its root's colour counts as `None`, as the paragraph
    /// command paints it. Two texts that paint alike paint one cached
    /// paragraph alike.
    pub(super) fn paint_alike(
        colors: &[Option<crate::styling::Color>],
        root: Option<crate::styling::Color>,
        other: &[Option<crate::styling::Color>],
        other_root: Option<crate::styling::Color>,
    ) -> bool {
        let relative = |root: Option<crate::styling::Color>| {
            move |color: &Option<crate::styling::Color>| color.filter(|color| Some(*color) != root)
        };
        colors
            .iter()
            .map(relative(root))
            .eq(other.iter().map(relative(other_root)))
    }

    /// Shapes resolved typography on Parley through `text_ctx`, with the
    /// layout's metrics read once from its lines. Every span
    /// carries its merged style; the root's style, scaled as a span's is, is
    /// the paragraph default, so a paragraph with no run (empty text)
    /// measures the line its style would, family and line height included.
    ///
    /// `max_lines` and the ellipsis cut it, so a dry probe measures what `layout`
    /// paints; its content widths are the whole text's all the same (#1085).
    pub(super) fn parley_paragraph(
        &self,
        text_ctx: &mut TextContext,
        text: &ResolvedText,
        shaped: ShapedBox,
    ) -> Result<crate::parley_text::ParagraphLayout, TextLayoutError> {
        text_ctx.shape(&self.paragraph_spec(text, shaped))
    }

    /// What [`Self::parley_paragraph`] shapes.
    fn paragraph_spec<'a>(
        &'a self,
        text: &'a ResolvedText,
        shaped: ShapedBox,
    ) -> crate::parley_text::ParagraphSpec<'a> {
        crate::parley_text::ParagraphSpec {
            font_weight_adjustment: self.font_weight_adjustment,
            spans: &text.spans,
            default_style: text.default_style.as_ref(),
            font_size: text.font_size,
            max_width: shaped.max_width,
            min_width: shaped.min_width,
            text_align: self.text_align,
            line_height: None,
            direction: self.text_direction.unwrap_or(TextDirection::Ltr),
            max_lines: self.max_lines.map(|lines| lines as usize),
            wrap: self.wrap,
            overflow: self.overflow,
            max_height: shaped.max_height,
        }
    }

    /// The box metrics a shaped result gives under the width constraints.
    pub(super) fn metrics_from(result: &TextLayoutResult, min_width: f64) -> LayoutMetrics {
        let width = result.width.max(min_width);
        LayoutMetrics {
            size: Size::new(width, result.height),
            alphabetic_baseline: result.alphabetic_baseline,
            // Shaper-derived (descent edge of the first line).
            ideographic_baseline: result.ideographic_baseline,
        }
    }

    /// `(min, max)` intrinsic widths: the widest unbreakable run, or the ellipsis
    /// where one may be shown and is wider, and the single-line width.
    pub(super) fn intrinsic_widths(
        &self,
        text_ctx: &mut TextContext,
        text: &ResolvedText,
    ) -> Result<(f64, f64), TextLayoutError> {
        let any = ShapedBox {
            min_width: 0.0,
            max_width: None,
            max_height: None,
        };
        Ok(self.parley_paragraph(text_ctx, text, any)?.content_widths())
    }

    // ===== Metrics =====

    /// Returns the computed size after layout.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` must be called first"
    )]
    pub fn size(&self) -> Size<f64> {
        self.layout_cache
            .current()
            .expect("layout() must be called before accessing size")
            .size
    }

    /// Returns the computed width after layout.
    #[must_use]
    pub fn width(&self) -> f64 {
        self.size().width
    }

    /// Returns the computed height after layout.
    #[must_use]
    pub fn height(&self) -> f64 {
        self.size().height
    }

    /// Returns the distance from the top to the alphabetic baseline.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` must be called first"
    )]
    pub fn compute_distance_to_actual_baseline(&self, baseline: TextBaseline) -> f64 {
        let metrics = self
            .layout_cache
            .current()
            .expect("layout() must be called before accessing baseline")
            .layout
            .metrics();

        match baseline {
            TextBaseline::Alphabetic => metrics.alphabetic_baseline,
            TextBaseline::Ideographic => metrics.ideographic_baseline,
        }
    }

    /// How much lower a text of one style has to stand for its first glyph to be where a line of the face
    /// that draws it has it: nothing where the first family of the text draws it, less than
    /// nothing where that one sits lower.
    ///
    /// Characters of several faces share the baseline of the first family's line, as words do. A
    /// symbol that is shown alone, such as an icon, has no neighbour to line up with, and is
    /// centred by its own face.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` must be called first"
    )]
    pub fn first_glyph_drop(&self) -> f64 {
        let cache = self
            .layout_cache
            .current()
            .expect("layout() must be called before accessing first_glyph_drop");
        f64::from(cache.layout.first_glyph_drop())
    }

    /// Whether some of the text is not shown: lines past the most it keeps, or what
    /// an ellipsis stands for ([`hidden_text`](Self::hidden_text)).
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` must be called first"
    )]
    pub fn did_exceed_max_lines(&self) -> bool {
        self.layout_cache
            .current()
            .expect("layout() must be called before accessing did_exceed_max_lines")
            .layout
            .metrics()
            .truncated
    }

    /// Whether some of the text stands outside a box of `size` whose top left corner is the
    /// text's own: a line wider or higher than the box, or the background of a span behind the
    /// white space a line ends with. What an ellipsis stands for is not laid out, so a text it
    /// cuts to the box stands in it.
    ///
    /// Whoever gives a [`TextOverflow`](crate::typography::TextOverflow) other than `Visible`
    /// clips such a text to its box.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` must be called first"
    )]
    pub fn overflows(&self, size: Size<f64>) -> bool {
        let cache = self
            .layout_cache
            .current()
            .expect("layout() must be called before accessing overflows");
        let painted = cache.decor.as_deref().is_some_and(SpanDecor::fills);
        !cache.layout.stands_in(size, painted)
    }

    // ===== Intrinsic dimensions =====
    //
    // Transient measurements that do NOT touch `layout_cache`, so a
    // parent may probe intrinsics without disturbing the painter's
    // committed layout. The widths are the whole text's, whatever `max_lines` keeps,
    // the least with room for an ellipsis; height and dry probes are cut as a layout is.
    // Returns 0 when no text is set.

    /// The width the text wants with no line wrapping — its single-line
    /// width.
    ///
    /// The whole text's, whatever `max_lines` keeps (#1085).
    ///
    /// Returns the precomputed value from the layout cache when it was
    /// measured against `text_ctx`'s fonts (O(1) after `layout()`).
    /// Otherwise measures through `text_ctx`.
    pub fn max_intrinsic_width(
        &self,
        text_ctx: &mut TextContext,
    ) -> Result<f64, super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed()).max_intrinsic_width(self)
    }

    /// The narrowest width the text can take without overflowing — the
    /// width of its widest unbreakable run, found by wrapping at every
    /// opportunity.
    ///
    /// The whole text's, whatever `max_lines` keeps (#1085). Where an ellipsis may
    /// stand for some of the text the width has room for it, or for the text on one
    /// line where that is narrower.
    ///
    /// Returns the precomputed value from the layout cache when it was
    /// measured against `text_ctx`'s fonts (O(1) after `layout()`).
    /// Otherwise measures through `text_ctx`.
    pub fn min_intrinsic_width(
        &self,
        text_ctx: &mut TextContext,
    ) -> Result<f64, super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed()).min_intrinsic_width(self)
    }

    /// The height the text takes when laid out at `width` — both the min
    /// and max intrinsic height for a paragraph.
    pub fn intrinsic_height(
        &self,
        text_ctx: &mut TextContext,
        width: f64,
    ) -> Result<f64, super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed())
            .intrinsic_height(self, width)
    }

    /// The size the text would take under the given width constraints,
    /// without committing to `layout_cache` (a dry layout). Returns `Size::ZERO` when no text
    /// is set.
    pub fn dry_size(
        &self,
        text_ctx: &mut TextContext,
        min_width: f64,
        max_width: f64,
    ) -> Result<Size<f64>, super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed())
            .dry_size(self, TextConstraints::of_width(min_width, max_width))
    }

    /// Where the first baseline of the given kind would sit after a dry
    /// layout under the width constraints, without touching
    /// `layout_cache`.
    pub fn dry_baseline(
        &self,
        text_ctx: &mut TextContext,
        min_width: f64,
        max_width: f64,
        baseline: TextBaseline,
    ) -> Result<Option<f64>, super::TextMeasurementError> {
        super::TextMeasurement::new(text_ctx, &super::TextSizing::fixed()).dry_baseline(
            self,
            TextConstraints::of_width(min_width, max_width),
            baseline,
        )
    }
}

/// Each shaped span's text and merged style, in shaping order; one span,
/// the common paragraph, sits inline.
pub(super) use crate::text_layout::AuthoredSpans;

/// The spans [`AuthoredSpans`] takes room for when it leaves its inline
/// span, the room a `Vec`'s first push takes.
const FIRST_SPILL: usize = 4;

/// Owned typography shared by a measurement's committed and transient shapes.
/// It never replaces the painter's authored span tree or crosses measurements.
pub(super) struct ResolvedText {
    pub(super) spans: AuthoredSpans,
    pub(super) default_style: Option<TextStyle>,
    pub(super) font_size: f32,
    pub(super) answers: super::sizing::ResolvedSizes,
}

/// Flattens an [`InlineSpan`] tree into per-run `(text, merged style)`
/// pairs in document order, applying style INHERITANCE: each child's
/// style merges over its ancestors' (`TextStyle::merge`), so a bold
/// child of a sized parent shapes bold at the parent's size.
///
/// **A placeholder root** is emitted as `\u{FFFC}` (Unicode Object
/// Replacement Character) with no style. The shaper gives it a glyph;
/// the caller tracks placeholder positions separately for widget
/// rendering.
///
/// Inheritance is merged before sizes are resolved, so the authored sizes
/// remain available for an exact answer lookup; shaping never reconstructs
/// them from scaled runs.
///
/// The pairs are written into `spare`, spans an earlier measurement gave
/// back ([`TextContext::spare_spans`]): each span's text is copied into the
/// room of the text that held its place, so a paragraph measured again asks
/// the heap for no span text that fits there.
///
/// Average and worst case O(total spans + text bytes): one pre-order
/// walk.
pub(super) fn collect_authored_spans(span: &InlineSpan, spare: AuthoredSpans) -> AuthoredSpans {
    let mut out = spare;
    let mut collected = 0;
    for_each_authored(span, |text, style| {
        if let Some((kept_text, kept_style)) = out.get_mut(collected) {
            kept_text.clear();
            kept_text.push_str(text);
            kept_style.clone_from(style);
        } else {
            // Leaving the inline span, take room for `FIRST_SPILL` spans, so
            // past it the spans grow to 4, 8, 16 and on as a `Vec`'s do.
            if out.len() == out.inline_size() {
                out.reserve_exact(FIRST_SPILL - out.len());
            }
            out.push((text.to_owned(), style.clone()));
        }
        collected += 1;
    });
    out.truncate(collected);
    out
}

/// The merged style of each span [`collect_authored_spans`] gives for
/// `span`, in the same order, without copying their text. One span's
/// style sits inline.
pub(super) fn authored_styles(span: &InlineSpan) -> SpanStyles {
    let mut out = SpanStyles::new();
    for_each_authored(span, |_, style| out.push(style.clone()));
    out
}

/// The merged styles of a paragraph's shaped spans, in shaping order.
pub(super) type SpanStyles = SmallVec<[Option<TextStyle>; 1]>;

/// The colour each of a paragraph's shaped spans paints with, in shaping
/// order; up to two sit inline.
pub(super) type SpanColors = SmallVec<[Option<crate::styling::Color>; 2]>;

/// Visits each shaped span of `span` in document order with its text and
/// its style merged over its ancestors'; a placeholder is visited as
/// `\u{FFFC}` with no style.
fn for_each_authored(span: &InlineSpan, mut visit: impl FnMut(&str, &Option<TextStyle>)) {
    fn walk(
        span: &crate::typography::TextSpan,
        inherited: Option<&TextStyle>,
        visit: &mut dyn FnMut(&str, &Option<TextStyle>),
    ) {
        let merged: Option<TextStyle> = match (inherited, span.style.as_ref()) {
            (Some(parent), Some(own)) => Some(parent.merge(own)),
            (Some(parent), None) => Some(parent.clone()),
            (None, Some(own)) => Some(own.clone()),
            (None, None) => None,
        };
        if let Some(text) = &span.text
            && !text.is_empty()
        {
            visit(text, &merged);
        }
        for child in &span.children {
            walk(child, merged.as_ref(), visit);
        }
    }

    match span {
        InlineSpan::Text(root) => walk(root, None, &mut visit),
        // The shaper gives the replacement character a glyph; its position
        // is tracked separately for widget rendering.
        InlineSpan::Placeholder(_placeholder) => visit("\u{FFFC}", &None),
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthoredSpans, collect_authored_spans};
    use crate::TextPainter;
    use crate::text_layout::{FontCollection, TextContext};
    use crate::typography::{InlineSpan, TextSpan, TextStyle};
    use flui_foundation::TextDirection;

    fn three_spans() -> InlineSpan {
        TextSpan::new("aaaa ")
            .with_child(TextSpan::styled(
                "bbbb ",
                TextStyle::default().with_font_size(20.0),
            ))
            .with_child(TextSpan::new("cccc dddd"))
            .into()
    }

    fn texts(spans: &AuthoredSpans) -> Vec<&str> {
        spans.iter().map(|(text, _)| text.as_str()).collect()
    }

    /// One span sits inline; leaving it takes room for four, as a `Vec`'s
    /// first push does, and past four the room doubles.
    #[test]
    fn authored_spans_keep_one_inline_and_then_grow_as_a_vec_does() {
        for (spans, room) in [(1, 1), (2, 4), (4, 4), (5, 8)] {
            let mut root = TextSpan::new("a");
            for _ in 1..spans {
                root = root.with_child(TextSpan::new(" b"));
            }
            let collected = collect_authored_spans(&InlineSpan::from(root), AuthoredSpans::new());
            assert_eq!(
                (collected.len(), collected.spilled(), collected.capacity()),
                (spans, spans > 1, room),
                "{spans} spans"
            );
        }
    }

    /// Spans collected into spare ones are the spans a fresh collection gives,
    /// however many spare spans there were, and a text that fits the room of
    /// the spare text in its place is written there.
    #[test]
    fn spans_collected_into_spare_ones_are_a_fresh_collection() {
        let text = three_spans();
        let fresh = collect_authored_spans(&text, AuthoredSpans::new());
        for spare_texts in [&[][..], &["x"], &["roomy enough", "y", "z", "w", "v"]] {
            let spare: AuthoredSpans = spare_texts
                .iter()
                .map(|t| {
                    let mut text = String::with_capacity(32);
                    text.push_str(t);
                    (text, Some(TextStyle::default().with_font_size(99.0)))
                })
                .collect();
            let first_room = spare.first().map(|(text, _)| text.as_ptr());
            let collected = collect_authored_spans(&text, spare);
            assert_eq!(collected, fresh, "over {} spare spans", spare_texts.len());
            if let Some(room) = first_room {
                assert_eq!(
                    collected[0].0.as_ptr(),
                    room,
                    "the first text is written into the first spare text's room"
                );
            }
        }
    }

    /// A context keeps the spans a measurement gives back emptied of their
    /// texts and styles, while their texts' room is small; past that it keeps
    /// none.
    #[test]
    fn a_context_keeps_small_spare_spans_empty() {
        let mut ctx = TextContext::new(&FontCollection::new());
        assert!(ctx.spare_spans().is_empty(), "a new context keeps none");

        ctx.keep_spans(collect_authored_spans(&three_spans(), AuthoredSpans::new()));
        let kept = ctx.spare_spans();
        assert_eq!(texts(&kept), ["", "", ""]);
        assert!(
            kept.iter()
                .all(|(text, style)| text.capacity() > 0 && style.is_none())
        );
        assert!(ctx.spare_spans().is_empty(), "taken spans are gone");

        let limit = crate::text_layout::SPARE_SPAN_TEXT;
        let at_limit: InlineSpan = TextSpan::new("a".repeat(limit)).into();
        ctx.keep_spans(collect_authored_spans(&at_limit, AuthoredSpans::new()));
        assert_eq!(
            ctx.spare_spans()[0].0.capacity(),
            limit,
            "room up to the limit is kept"
        );
        let long: InlineSpan = TextSpan::new("a".repeat(limit + 1)).into();
        ctx.keep_spans(collect_authored_spans(&long, AuthoredSpans::new()));
        assert!(
            ctx.spare_spans().is_empty(),
            "a long text's room is not kept"
        );
    }

    /// A reclaim drops the spare spans with the rest of the scratch buffers.
    #[test]
    fn a_reclaim_drops_the_spare_spans() {
        let mut ctx = TextContext::new(&FontCollection::new());
        ctx.keep_spans(collect_authored_spans(&three_spans(), AuthoredSpans::new()));
        ctx.reclaim(flui_foundation::memory::MemoryPressureLevel::Moderate);
        assert!(ctx.spare_spans().is_empty());
    }

    /// A dry size is at least the minimum width it is asked at, as a layout's.
    #[test]
    fn a_dry_size_is_at_least_its_min_width() {
        let mut ctx = TextContext::new(&FontCollection::new());
        let painter = TextPainter::new()
            .with_text(three_spans())
            .with_text_direction(TextDirection::Ltr);
        let size = painter
            .dry_size(&mut ctx, 500.0, 600.0)
            .expect("valid fixture measures");
        assert!((size.width - 500.0).abs() < f64::EPSILON, "{size:?}");
    }

    /// Each measurement gives its spans back to its context: a layout, the
    /// intrinsic widths and a dry size each leave the painter's spans there.
    #[test]
    fn every_measurement_gives_its_spans_back() {
        let fonts = FontCollection::new();
        let painter = || {
            TextPainter::new()
                .with_text(three_spans())
                .with_text_direction(TextDirection::Ltr)
        };
        type Measure<'a> = &'a dyn Fn(&mut TextContext);
        let measures: [(&str, Measure<'_>); 3] = [
            ("layout", &|ctx| {
                painter()
                    .layout(ctx, 0.0, 300.0)
                    .expect("valid fixture lays out");
            }),
            ("intrinsic widths", &|ctx| {
                painter()
                    .min_intrinsic_width(ctx)
                    .expect("valid fixture measures");
            }),
            ("dry size", &|ctx| {
                painter()
                    .dry_size(ctx, 0.0, 300.0)
                    .expect("valid fixture measures");
            }),
        ];
        for (name, measure) in measures {
            let mut ctx = TextContext::new(&fonts);
            measure(&mut ctx);
            assert_eq!(texts(&ctx.spare_spans()), ["", "", ""], "{name}");
        }
    }
}
