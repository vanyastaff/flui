//! `TextPainter` painting and cursor queries over what
//! [`super::measure`]'s `layout()` cached: paint records its paragraph, and
//! the cursor queries read the layout that measured it.

use std::ops::Range;
use std::sync::Arc;

use crate::typography::{
    LineMetrics, TextBox, TextDecoration, TextLineBounds, TextLineLayout, TextPosition, TextRange,
    TextStyle,
};
use flui_foundation::geometry::{Offset, Rect};

use super::decoration::{self, Fills, Pass, RuledStretch};
use super::footprint::Footprint;
use super::{TextLayoutCache, TextPainter, built_once};
use crate::canvas::{Canvas, Outline};
use crate::display_list::{DamageExtent, PlacedFills, ShapedParagraph, UNFILLED};
use crate::styling::Color;
use crate::text_layout::drawn_fill;

impl TextPainter {
    /// The cached layout a cursor query reads.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been called.
    #[expect(clippy::panic, reason = "documented precondition: layout() runs first")]
    pub(super) fn laid_out(&self, query: &str) -> &TextLayoutCache {
        self.layout_cache.as_ref().unwrap_or_else(|| {
            panic!(
                "BUG: TextPainter::layout() must be called before {query}() — it reads the cached \
                 layout that layout() populates"
            )
        })
    }

    /// The glyphs [`Self::paint`] draws, for a caller that sets them along a line or under a halo of
    /// their own ([`ShapedParagraph::along`], [`ShapedParagraph::halo`]). The backgrounds, shadows and
    /// decorations of its spans are not among them.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn shaped(&self) -> Arc<ShapedParagraph> {
        let cache = self.laid_out("shaped");
        Arc::clone(built_once(&cache.paragraph, || {
            cache.layout.painted(&cache.fills)
        }))
    }

    // ===== Cursor and Selection =====

    /// Returns the offset of the caret before the text at `position`: the
    /// top-left of a caret as tall as its line.
    ///
    /// Per scalar: an offset inside a grapheme (between `e` and a combining
    /// mark) gets its own caret, a proportional slice of the grapheme, so an
    /// input method asking for one scalar's rect gets one. Where the text
    /// before and after `position` is painted apart (a soft wrap, a bidi run
    /// boundary), [`TextAffinity::Downstream`](crate::typography::TextAffinity)
    /// takes the side after it and `Upstream` the side before; after a hard
    /// break the caret starts the next line. An offset past the kept text
    /// (dropped lines) answers the kept text's end, and one in the text an ellipsis
    /// stands for a place in the ellipsis.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn offset_for_caret(&self, position: TextPosition) -> Offset<f64> {
        let cache = self.laid_out("offset_for_caret");
        cache.layout.caret(position)
    }

    /// Returns the text position for a screen offset: the grapheme boundary
    /// nearest the point on the line under it.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn position_for_offset(&self, offset: Offset<f64>) -> TextPosition {
        let cache = self.laid_out("position_for_offset");
        cache.layout.position_at(offset)
    }

    /// The line the caret at `position` is painted on: at a soft wrap the one
    /// that ends there upstream and the one that starts there downstream.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn line_of(&self, position: TextPosition) -> usize {
        self.laid_out("line_of").layout.line_of(position)
    }

    /// Where line `line` is and which text it holds, `None` past the last
    /// one.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn line_bounds(&self, line: usize) -> Option<TextLineBounds> {
        self.laid_out("line_bounds").layout.line_bounds(line)
    }

    /// The lines whose boxes reach into `top..bottom` of the painted box:
    /// what a viewport over the text shows.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn lines_between(&self, top: f64, bottom: f64) -> Range<usize> {
        self.laid_out("lines_between")
            .layout
            .lines_between(top, bottom)
    }

    /// Returns metrics for each kept line of the laid out text.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn line_metrics(&self) -> Vec<LineMetrics> {
        self.laid_out("line_metrics").layout.line_metrics()
    }

    /// Returns each kept line's runs of one direction, in logical order,
    /// with the extended grapheme clusters they hold where they are painted:
    /// the layout a text field describes to assistive technology. Built once
    /// per layout, on the first query.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn line_layouts(&self) -> &[TextLineLayout] {
        self.laid_out("line_layouts").layout.line_layouts()
    }

    /// Returns the boxes of the text between `start` and `end`: one per
    /// stretch of one direction on one line, in visual order, each carrying
    /// its run's direction and as tall as its line.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn boxes_for_selection(&self, start: usize, end: usize) -> Vec<TextBox> {
        let cache = self.laid_out("boxes_for_selection");
        cache.layout.boxes(TextRange::new(start, end))
    }

    /// The ranges of the text an ellipsis stands for, in order: none where all of it
    /// is laid out, one for each line that is cut.
    ///
    /// What the edge of a box clips is laid out, and is in none, and neither is what
    /// `max_lines` drops where no ellipsis stands for it.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    pub fn hidden_text(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.laid_out("hidden_text").layout.hidden_text()
    }

    /// Returns the word boundary at the given text position.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    #[must_use]
    pub fn word_boundary(&self, position: TextPosition) -> TextRange {
        self.laid_out("word_boundary")
            .layout
            .word_boundary(position)
    }

    // ===== Painting =====

    /// The rect, from the text's top left, that [`paint`](Self::paint) stays in: its box and the
    /// ink its glyphs put outside it. It is read off the lines, and nothing is built for it.
    ///
    /// `None` before a layout and where only the painting tells: a span has a background, a
    /// shadow or a decoration, a line is cut, ends with the hyphen of a soft one or was taken over from
    /// a layout at another width, or
    /// a face gives no bounds.
    #[must_use]
    pub fn ink_bounds(&self) -> Option<Rect<f64>> {
        let cache = self.layout_cache.as_ref()?;
        if cache.decor.is_some() || !cache.layout.knows_ink() {
            return None;
        }
        let outline = Footprint::of(&cache.layout).glyphs_at(Offset::ZERO)?;
        outline.extent.covering_rect()
    }

    /// Paints the text onto the canvas at the given offset: each span's
    /// background, then the shadows spans cast in list order, then the
    /// underlines and overlines of their decorations, the glyphs, and last
    /// the line-throughs (ADR-0309 §2, ADR-0310 §4). Text that paints none of
    /// them records its paragraph op alone.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    pub fn paint(&self, canvas: &mut Canvas, offset: Offset<f64>) {
        self.paint_in(canvas, offset, UNFILLED, &[]);
    }

    /// Paints the text as [`paint`](Self::paint) does, with `color` in place
    /// of black where its root and a span name no fill: a colour read at
    /// paint, for which nothing is shaped (ADR-0423 §4). A root or a span that
    /// names a fill keeps it.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    pub fn paint_with_root_color(&self, canvas: &mut Canvas, offset: Offset<f64>, color: Color) {
        self.paint_in(canvas, offset, color, &[]);
    }

    /// Paints the text as [`paint`](Self::paint) does, and draws each
    /// decoration of `ranges` along the bytes of its range as though their
    /// span were styled with it: where the font puts its lines, in the
    /// fill of the glyphs it runs along unless it names a colour, and in the
    /// same order (ADR-0310 §5). An input method's composing region is drawn
    /// this way. A range's decoration is drawn beside any its span already
    /// has, and along an ellipsis that stands for some of the range. The
    /// ranges are in the order of the text and apart from each other.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](super::TextPainter::layout) has not been
    /// called.
    pub fn paint_with_decorations(
        &self,
        canvas: &mut Canvas,
        offset: Offset<f64>,
        ranges: &[(Range<usize>, TextDecoration)],
    ) {
        self.paint_in(canvas, offset, UNFILLED, ranges);
    }

    /// Paints the text, in `unfilled` where it names no fill, with the
    /// decorations of `ranges` besides its own.
    #[expect(
        clippy::expect_used,
        reason = "documented precondition: `layout()` has run and the text is set"
    )]
    fn paint_in(
        &self,
        canvas: &mut Canvas,
        offset: Offset<f64>,
        unfilled: Color,
        ranges: &[(Range<usize>, TextDecoration)],
    ) {
        // Check `text` first: it is the *root-cause* precondition.
        // If both `text` and `layout_cache` are unset, "text must be
        // set" is the actionable message — the cache only exists
        // because `layout()` ran, and `layout()` requires `text`.
        let text = self
            .text
            .as_ref()
            .expect("BUG: TextPainter.text must be set before paint() — TextPainter::layout() requires text to be set, and paint() requires layout() to have run first");

        let cache = self
            .layout_cache
            .as_ref()
            .expect("BUG: TextPainter::layout() must be called before paint() — it reads the cached layout that layout() populates");

        paint_laid_out(canvas, cache, text.style(), offset, unfilled, ranges);
    }
}

/// [`TextPainter::paint`] of what `cache` holds, a text of the root style `style`.
fn paint_laid_out(
    canvas: &mut Canvas,
    cache: &TextLayoutCache,
    style: Option<&TextStyle>,
    offset: Offset<f64>,
    unfilled: Color,
    ranges: &[(Range<usize>, TextDecoration)],
) {
    let fill = drawn_fill(style, unfilled, || cache.layout.box_of_text());
    let measured = measure_beside_glyphs(canvas, cache, offset, ranges);
    let only_measures = canvas.only_measures();
    let mut stretches = std::borrow::Cow::Borrowed(&[][..]);
    if let Some(decor) = &cache.decor {
        if !measured {
            read_places(cache, only_measures, || {
                decor.paint_backgrounds(canvas, &cache.layout, offset);
            });
        }
        decor.paint_shadows(canvas, &cache.layout, offset);
        if !measured {
            stretches = read_places(cache, only_measures, || {
                decor.decorated(&cache.layout, &cache.fills, &fill)
            });
        }
    }
    if !measured && !ranges.is_empty() {
        let ranged = read_places(cache, only_measures, || {
            RuledStretch::along_ranges(&cache.layout, 0, ranges, &cache.fills, fill.color())
        });
        stretches.to_mut().extend(ranged);
    }
    let spans = if stretches.iter().any(RuledStretch::takes_a_spans_gradient) {
        read_places(cache, only_measures, || cache.fills.placed(&cache.layout))
    } else {
        PlacedFills::default()
    };
    let fills = Fills {
        root: &fill,
        spans,
        at: offset,
    };
    decoration::draw(canvas, &stretches, &fills, offset, Pass::UnderGlyphs);
    // The very paragraph this painter measured: what the engine
    // rasterises is, by identity, what was laid out. Its glyphs are
    // collected for a drawing alone.
    canvas.draw_or_measure(
        || Footprint::of(&cache.layout).glyphs_at(offset),
        |canvas| {
            let painted = built_once(&cache.paragraph, || cache.layout.painted(&cache.fills));
            canvas.draw_paragraph(painted, offset, fill.clone());
        },
    );
    decoration::draw(canvas, &stretches, &fills, offset, Pass::OverGlyphs);
}

/// What `read` answers of where the lines of `cache` stand. A measure answers with a box for the
/// lines of the next widths ([`measure_beside_glyphs`]), so what it reads of these has none of those
/// placed.
fn read_places<R>(cache: &TextLayoutCache, only_measures: bool, read: impl FnOnce() -> R) -> R {
    if only_measures {
        cache.layout.read_once(read)
    } else {
        read()
    }
}

/// Adds to a canvas that only measures the box the backgrounds and the decorations of `cache` and
/// of `ranges` are drawn in, where its lines are placed for nothing else: a paragraph out of view
/// goes from width to width without that. Says whether it did, and then nothing of them is drawn.
fn measure_beside_glyphs(
    canvas: &mut Canvas,
    cache: &TextLayoutCache,
    offset: Offset<f64>,
    ranges: &[(Range<usize>, TextDecoration)],
) -> bool {
    let (draws, thickest) = cache
        .decor
        .as_ref()
        .map_or((false, None), |decor| decor.beside_glyphs());
    let of_ranges = ranges
        .iter()
        .map(|(_, decoration)| f64::from(decoration.thickness.get()));
    let thickest = of_ranges.chain(thickest).reduce(f64::max);
    if !draws && thickest.is_none() {
        return false;
    }
    canvas.leave_count_in_doubt();
    if !canvas.only_measures() {
        return false;
    }
    let Some(room) = cache.layout.room_beside_glyphs(thickest) else {
        return false;
    };
    canvas.draw_or_measure(
        || {
            let bounds = room.translate_offset(offset);
            offset.is_finite().then(|| Outline {
                bounds,
                extent: DamageExtent::of_bound(bounds),
            })
        },
        |_| {},
    );
    true
}
