//! Drawing the blocks in view as the one paragraph they are.

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use smallvec::SmallVec;

use super::blocks::LaidBlock;
use super::{Block, LayoutValidity, LongTextPainter};
use crate::canvas::Canvas;
use crate::display_list::{PlacedFills, ShapedParagraph, UNFILLED};
use crate::parley_text::GlyphFills;
use crate::text_layout::drawn_fill;
use crate::text_painter::decor::{SpanDecor, paint_shadow, shadow_reach};
use crate::text_painter::decoration::{self, Fills, Pass, RuledStretch};
use crate::text_painter::footprint::Footprint;
use crate::typography::SpanPaint;
use crate::typography::TextDecoration;

/// How many blocks in view need no room on the heap: a screen of text shows about
/// that many.
const INLINE_BLOCKS: usize = 8;

/// Glyphs in view, and the shadows they cast, are drawn from one place down the
/// text, a multiple of this at or above the first of them, and how far below it a
/// block starts is in the baselines of its glyphs. A raster rounds a paragraph's
/// place and the baselines in it apart
/// ([`ShapedRun::placed_glyphs`](crate::ShapedRun::placed_glyphs)), so a place for
/// each block would set the lines on both sides of a cut a pixel too near or too
/// far at a scale that makes the place no whole pixel, and a shadow a pixel off its
/// glyphs. Within the first of these lengths every line lands where it does in one
/// paragraph.
///
/// A baseline is an `f32`, which up to twice this length tells a 128th of a pixel
/// apart; a view that shows more takes the next place there.
const PLACES: f64 = 65_536.0;

/// The most em an accent, a tail or marks stacked over a letter reach out of the
/// line that holds them. A pile of a dozen marks fits; what a taller one leaves
/// is painted only while its block is in view.
const GLYPH_REACH: f64 = 4.0;

/// The most em a decoration of the font's own thickness reaches out of its line.
/// The second line of a double one ends three thicknesses from where the first
/// starts, and fonts recommend about a sixteenth of an em.
const DECORATION_REACH: f64 = 0.5;

/// A block in view, and where it is drawn.
struct VisibleBlock<'a> {
    block: &'a Block,
    laid: &'a LaidBlock,
    decor: Option<&'a SpanDecor>,
    /// Its top-left, which its bars are drawn from.
    at: Offset<f64>,
    /// How far below `place` its first line is.
    lead: f32,
    /// Where its glyphs are drawn from, and their shadows with them.
    place: Offset<f64>,
}

impl VisibleBlock<'_> {
    /// How far its glyphs reach from their place.
    fn footprint(&self) -> Footprint {
        Footprint::of(&self.laid.layout).lowered(self.lead)
    }

    fn glyphs(&self) -> Arc<ShapedParagraph> {
        self.laid.glyphs(self.lead)
    }
}

impl LongTextPainter {
    /// Paints the part of the text between `shown.start` and `shown.end` down it,
    /// with the text's top-left at `offset`: what a viewport shows. Blocks are
    /// painted whole, so a caller clips.
    ///
    /// `ranges` are drawn as
    /// [`TextPainter::paint_with_decorations`](crate::TextPainter::paint_with_decorations)
    /// draws them, and the layers lie as they do there over the whole text at
    /// once: every background, then every shadow, the lines under the glyphs, the
    /// glyphs and the lines over them, so that no block's covers another's.
    ///
    /// # Panics
    ///
    /// Panics without a [layout](Self::has_layout).
    #[expect(clippy::panic, reason = "documented precondition: layout() runs first")]
    pub fn paint(
        &self,
        canvas: &mut Canvas,
        offset: Offset<f64>,
        shown: Range<f64>,
        ranges: &[(Range<usize>, TextDecoration)],
    ) {
        let LayoutValidity::Whole(laid_as, _) = &self.layout_validity else {
            panic!("BUG: LongTextPainter::layout() must be called before paint()");
        };
        let paint = SpanPaint::of(&self.style);
        let ink = ink_reach(f64::from(laid_as.resolved_style.font_size), &paint, ranges);
        let (first, end) = self.blocks.reaching(shown.start - ink, shown.end + ink);
        let mut place = f64::NEG_INFINITY;
        let blocks: SmallVec<[VisibleBlock<'_>; INLINE_BLOCKS]> = (first..end)
            .map(|index| {
                let (block, laid) = self.laid(index);
                if block.top - place >= 2.0 * PLACES {
                    place = (block.top / PLACES).floor() * PLACES;
                }
                VisibleBlock {
                    block,
                    laid,
                    decor: laid.decor(paint),
                    at: Offset::new(offset.dx, offset.dy + block.top),
                    lead: narrowed(block.top - place),
                    place: Offset::new(offset.dx, offset.dy + place),
                }
            })
            .collect();

        for visible_block in &blocks {
            if let Some(decor) = visible_block.decor {
                decor.paint_backgrounds(canvas, &visible_block.laid.layout, visible_block.at);
            }
        }
        for shadow in paint.shadows.unwrap_or_default() {
            for visible_block in &blocks {
                paint_shadow(
                    canvas,
                    || visible_block.footprint(),
                    || Some(visible_block.glyphs()).filter(|glyphs| glyphs.runs().len() > 0),
                    visible_block.place,
                    shadow,
                );
            }
        }

        // One gradient over the whole text, whichever blocks are in view.
        let fill = drawn_fill(Some(&self.style), UNFILLED, || self.blocks.box_of_text());
        let decorated: SmallVec<[_; INLINE_BLOCKS]> = blocks
            .iter()
            .map(|visible_block| {
                let layout = &visible_block.laid.layout;
                let mut stretches: std::borrow::Cow<'_, [RuledStretch]> = visible_block
                    .decor
                    .map_or(std::borrow::Cow::Borrowed(&[]), |decor| {
                        decor.decorated(layout, &GlyphFills::default(), &fill)
                    });
                let text = visible_block.block.text();
                let from = ranges.partition_point(|(range, _)| range.end <= text.start);
                let ranges = &ranges[from..];
                let to = ranges.partition_point(|(range, _)| range.start < text.end);
                let ranged = RuledStretch::along_ranges(
                    layout,
                    text.start,
                    &ranges[..to],
                    &GlyphFills::default(),
                    fill.color(),
                );
                if !ranged.is_empty() {
                    stretches.to_mut().extend(ranged);
                }
                stretches
            })
            .collect();
        let fills = Fills {
            root: &fill,
            spans: PlacedFills::default(),
            at: offset,
        };
        for (stretches, shown) in decorated.iter().zip(&blocks) {
            decoration::draw(canvas, stretches, &fills, shown.at, Pass::UnderGlyphs);
        }
        // Glyphs are drawn from their place down the text, and what they are filled with
        // stands above it by as much.
        let mut from = (offset, fill.clone());
        for visible_block in &blocks {
            if from.0 != visible_block.place {
                from = (
                    visible_block.place,
                    fill.raised(visible_block.place.dy - offset.dy),
                );
            }
            canvas.draw_or_measure(
                || visible_block.footprint().glyphs_at(visible_block.place),
                |canvas| {
                    canvas.draw_paragraph(
                        &visible_block.glyphs(),
                        visible_block.place,
                        from.1.clone(),
                    );
                },
            );
        }
        for (stretches, shown) in decorated.iter().zip(&blocks) {
            decoration::draw(canvas, stretches, &fills, shown.at, Pass::OverGlyphs);
        }
    }
}

/// How far ink reaches above and below the line that leaves it, whose font is `em`
/// tall, of a text that is painted as `paint` with `ranges` decorated: a glyph, a
/// shadow it casts, or a decoration.
fn ink_reach(em: f64, paint: &SpanPaint<'_>, ranges: &[(Range<usize>, TextDecoration)]) -> f64 {
    let shadow = paint
        .shadows
        .unwrap_or_default()
        .iter()
        .map(shadow_reach)
        .fold(0.0, f64::max);
    let decoration = ranges
        .iter()
        .map(|(_, decoration)| *decoration)
        .chain(paint.decoration)
        .map(|decoration| f64::from(decoration.thickness.get()))
        .fold(0.0, f64::max);
    (em * GLYPH_REACH + shadow).max(em * DECORATION_REACH * decoration)
}

/// How far below its place a block's first line is, as the glyphs take it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a length under twice PLACES narrows to a baseline's f32"
)]
fn narrowed(lead: f64) -> f32 {
    lead as f32
}
