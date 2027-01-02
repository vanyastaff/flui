//! [`LongTextPainter`]: lays a text of many paragraphs out in blocks of them, so
//! that an edit lays out the blocks it touches and a viewport paints the ones it
//! shows (ADR-0492).
//!
//! - `cut`: where a text may be cut, and how it is.
//! - `blocks`: the blocks with their layouts, and where each lies in the text.
//! - `query`: caret, selection, hit-test, line and word queries.
//! - `paint`: the blocks in view, drawn as one paragraph is.

mod blocks;
mod cut;
mod paint;
mod query;

use flui_foundation::geometry::Size;
use flui_foundation::{TextDirection, TextEdit};

pub use blocks::LinesMemo;
pub use query::LineLayouts;

use blocks::{Block, Blocks};

use super::constraints::{shaping_widths, text_width};
use super::measurement::prepare;
use super::placeholders::{Boxes, boxes_at};
use super::sizing::{Policy, leased};
use super::{
    Invalidation, TextBaseline, TextMeasurement, TextMeasurementError, TextPainter,
    TextResolvedSize, TextSizing,
};
use crate::parley_text::{InlineBoxSpec, ParagraphLayout, ParagraphSpec, ReusableShaping};
use crate::text_layout::{FontsKey, TextContext, TextLayoutError};
use crate::typography::{
    Hyphens, InlineSpan, SharedText, TextAlign, TextIndent, TextLanguage, TextOverflow, TextSpan,
    TextStyle, TextWrap,
};

/// Lays out and paints a text of one style that may be long and is edited: what
/// a field of many lines holds.
///
/// It answers what a [`TextPainter`] answers over the same text and paints the
/// same glyphs, and what it costs differs. The text is cut into blocks, each a
/// few whole paragraphs in one layout. [`set_text`](Self::set_text) finds the one
/// stretch that differs and the next [`layout`](Self::layout) lays out the
/// blocks it touches, whatever the length of the text; the others keep
/// their layouts and what was painted of them. [`paint`](Self::paint) records
/// the blocks in view.
///
/// Every block is laid out, in view or not, so the height, a caret and a line are
/// exact everywhere in the text.
///
/// One thing may differ: a character of no script (a digit, a space, a mark) that
/// begins a paragraph after one in another script is shaped in the script of its
/// own block, where a font has glyphs for it by script (ADR-0492 §1).
///
/// A box in the text is a U+FFFC of it at a byte [`set_text`](Self::set_text) names, on the
/// baseline of its line and sized by [`TextMeasurement::placeholders`]. A box of another size lays
/// out the block that holds it alone.
///
/// A text it does not serve is a [`TextPainter`]'s: spans of several styles,
/// a line limit, an ellipsis.
#[derive(Debug)]
pub struct LongTextPainter {
    text: String,
    /// The byte of each U+FFFC of the text that is a measured placeholder, in text order.
    placeholders: Vec<usize>,
    style: TextStyle,
    text_align: TextAlign,
    text_direction: TextDirection,
    language: Option<TextLanguage>,
    /// An authored authority replaces presentation inheritance, including fixed.
    text_sizing: Option<TextSizing>,
    font_weight_adjustment: i32,
    blocks: Blocks,
    layout_validity: LayoutValidity,
    /// A layout an edit dropped, whose buffers the next layout builds into.
    spare: Option<ParagraphLayout>,
}

/// What the blocks' layouts are good for.
#[derive(Debug, Default)]
enum LayoutValidity {
    /// Nothing: what shapes them has changed, or a layout ended half way.
    #[default]
    No,
    /// The blocks that have one were laid out as said; an edit has left others
    /// without, so no query may read them.
    InPart(LaidAs),
    /// Every block has one, and the text is this large.
    Whole(LaidAs, Size<f64>),
}

/// What the blocks were laid out with, the same for all.
#[derive(Debug)]
struct LaidAs {
    /// The collection the layouts were shaped on and its generation.
    fonts: FontsKey,
    sizing: Policy,
    /// The language they were shaped in where the style names none.
    language: Option<TextLanguage>,
    resolved_style: ResolvedStyle,
    /// The width their lines are broken at.
    max_width: Option<f32>,
    /// The aligned box width every surviving laid block currently stands in.
    box_width: f32,
    /// The maximum `Block::reach` across all blocks at the last committed layout.
    max_reach: f32,
    /// Whether the last committed layout contained inline placeholder boxes.
    had_boxes: bool,
}

impl LaidAs {
    fn stands_for(
        &self,
        fonts: &FontsKey,
        sizing: &TextSizing,
        language: Option<TextLanguage>,
    ) -> bool {
        self.fonts.matches(fonts) && self.sizing.matches(sizing) && self.language == language
    }
}

/// The text's style under one sizing authority.
#[derive(Debug)]
struct ResolvedStyle {
    /// The style a block is shaped with, in the colour it was resolved in: a recolour leaves it
    /// and every block as they are, and the blocks are painted in the painter's own.
    style: Option<TextStyle>,
    font_size: f32,
    /// Live resolved answers remain authoritative after warm-cache eviction.
    answers: Box<[TextResolvedSize]>,
}

/// The widths a block is laid out at: the least its box is wide, and the most
/// its lines are.
type Widths = (f32, Option<f32>);

impl LongTextPainter {
    /// A painter of `text` in `style`, whose paragraphs read in `direction`.
    #[must_use]
    pub fn new(text: impl Into<String>, style: TextStyle, direction: TextDirection) -> Self {
        let text = text.into();
        Self {
            blocks: Blocks::of(&text),
            placeholders: Vec::new(),
            text,
            style,
            text_align: TextAlign::Start,
            text_direction: direction,
            language: None,
            text_sizing: None,
            font_weight_adjustment: 0,
            layout_validity: LayoutValidity::No,
            spare: None,
        }
    }

    // ===== Getters =====

    /// The text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The byte offset of each measured placeholder of the text, in text order.
    #[must_use]
    pub fn placeholders(&self) -> &[usize] {
        &self.placeholders
    }

    /// The text's style, as it was authored.
    #[must_use]
    pub fn style(&self) -> &TextStyle {
        &self.style
    }

    /// The text alignment.
    #[must_use]
    pub fn text_align(&self) -> TextAlign {
        self.text_align
    }

    /// The base direction of every paragraph.
    #[must_use]
    pub fn text_direction(&self) -> TextDirection {
        self.text_direction
    }

    /// The language of the text where its style names none.
    #[must_use]
    pub fn language(&self) -> Option<TextLanguage> {
        self.language
    }

    /// The authored authority override; absent values inherit at measurement.
    #[must_use]
    pub fn text_sizing(&self) -> Option<&TextSizing> {
        self.text_sizing.as_ref()
    }

    /// The signed adjustment used to resolve authored weights for shaping.
    #[must_use]
    pub const fn font_weight_adjustment(&self) -> i32 {
        self.font_weight_adjustment
    }

    /// Whether [`layout`](Self::layout) has run since the text or a setting last
    /// changed: whether the queries, which panic without it, may be asked.
    #[must_use]
    pub fn has_layout(&self) -> bool {
        matches!(self.layout_validity, LayoutValidity::Whole(..))
    }

    // ===== Setters =====

    /// Sets the text, and the byte offset of each U+FFFC of it that is a measured placeholder,
    /// in text order. A change is a [`Layout`](Invalidation::Layout) of the
    /// blocks it touches: the painter has no layout until the next
    /// [`layout`](Self::layout), and that one keeps the others.
    ///
    /// An offset where the text has no U+FFFC, or out of order, fails the next layout with
    /// [`InvalidPlaceholderOffset`](TextLayoutError::InvalidPlaceholderOffset).
    pub fn set_text(&mut self, text: &str, placeholders: &[usize]) -> Invalidation {
        let edit = TextEdit::between(&self.text, text);
        if edit.is_none() && self.placeholders == placeholders {
            return Invalidation::None;
        }
        // The blocks are read and laid out from again only once they are cut to
        // the new text: there is no layout until then.
        let layout_validity = std::mem::take(&mut self.layout_validity);
        self.placeholders.clear();
        self.placeholders.extend_from_slice(placeholders);
        if let Some(edit) = edit {
            let inserted = edit.removed.start..edit.removed.start + edit.inserted;
            self.text
                .replace_range(edit.removed.clone(), &text[inserted]);
            if let Some(dropped) = self.blocks.edit(&self.text, &edit) {
                self.spare = Some(dropped);
            }
        }
        self.layout_validity = match layout_validity {
            LayoutValidity::Whole(with, _) | LayoutValidity::InPart(with) => {
                LayoutValidity::InPart(with)
            }
            LayoutValidity::No => LayoutValidity::No,
        };
        Invalidation::Layout
    }

    /// Sets the style of the whole text and reports what that invalidates: a
    /// colour, a background, a shadow or a decoration is painted over the
    /// layouts there are, and anything else lays every block out.
    pub fn set_style(&mut self, style: TextStyle) -> Invalidation {
        if self.style == style {
            return Invalidation::None;
        }
        let shapes_alike = self.style.layout_affecting_eq(&style);
        self.style = style;
        if shapes_alike {
            self.blocks.repaint();
            return Invalidation::Paint;
        }
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    /// Sets the text alignment.
    pub fn set_text_align(&mut self, align: TextAlign) -> Invalidation {
        if self.text_align == align {
            return Invalidation::None;
        }
        self.text_align = align;
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    /// Sets the language of the text where its style names none.
    pub fn set_language(&mut self, language: Option<TextLanguage>) -> Invalidation {
        if self.language == language {
            return Invalidation::None;
        }
        self.language = language;
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    /// Sets the base direction of every paragraph.
    pub fn set_text_direction(&mut self, direction: TextDirection) -> Invalidation {
        if self.text_direction == direction {
            return Invalidation::None;
        }
        self.text_direction = direction;
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    /// Replaces the inherited numeric sizing, or restores inheritance with `None`.
    pub fn set_text_sizing(&mut self, sizing: Option<TextSizing>) -> Invalidation {
        let changed = self.text_sizing != sizing;
        // Same-capture attempt views change ownership, not glyph geometry.
        self.text_sizing = sizing;
        if !changed {
            return Invalidation::None;
        }
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    /// Changes the resolved weight policy.
    pub fn set_font_weight_adjustment(&mut self, adjustment: i32) -> Invalidation {
        if self.font_weight_adjustment == adjustment {
            return Invalidation::None;
        }
        self.font_weight_adjustment = adjustment;
        self.layout_validity = LayoutValidity::No;
        Invalidation::Layout
    }

    // ===== Layout =====

    /// Lays the text out within the given width constraints.
    ///
    /// A block keeps its layout while its text, the settings and `measurement`'s
    /// fonts, sizing and language are the ones it was laid out with. At another width the
    /// lines it moves are added up from its shaping, and broken again where sums do
    /// not tell them (ADR-0491).
    ///
    /// A failed layout leaves the painter without one, and the next lays every
    /// block out.
    pub fn layout(
        &mut self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
    ) -> Result<(), TextMeasurementError> {
        measurement.context.note_lent();
        let sizing = measurement.sizing.selected(self.text_sizing.as_ref());
        let language = self.language.or(measurement.default_language);
        let fonts = TextPainter::font_key(measurement.context);
        // Taken for the time of the layout: where it ends early, by an error or a
        // panic, the blocks are in no state to be read.
        let laid_as = match std::mem::take(&mut self.layout_validity) {
            LayoutValidity::Whole(with, _) | LayoutValidity::InPart(with) => Some(with),
            LayoutValidity::No => None,
        }
        .filter(|with| with.stands_for(&fonts, &sizing, language));
        let kept = laid_as.is_some();
        let boxes = boxes_at(&self.text, &self.placeholders, measurement.placeholders)?;
        let (least, most) = shaping_widths(min_width, max_width)?;
        let mut laid_as = if let Some(with) = laid_as {
            sizing.retain_resolved(&with.resolved_style.answers);
            with
        } else {
            let resolved_style = self.resolve(measurement.context, &sizing)?;
            LaidAs {
                fonts,
                sizing: sizing.0,
                language,
                resolved_style,
                max_width: most,
                box_width: least,
                max_reach: 0.0,
                had_boxes: false,
            }
        };
        if !kept {
            self.blocks.mark_all_dirty();
        }

        let context = &mut *measurement.context;
        let mut shaper = Shaper {
            text: &self.text,
            resolved_style: &laid_as.resolved_style,
            text_align: self.text_align,
            text_direction: self.text_direction,
            language,
            font_weight_adjustment: self.font_weight_adjustment,
            boxes: &boxes,
            own_boxes: Boxes::new(),
            room: self.spare.take(),
        };
        let last = self.blocks.all().len() - 1;
        // The widest line, over every block, is how wide the box is that aligns
        // them all, and it is known once each has its lines. They are laid out in
        // the box that the lines measured last ask for, which is the right one
        // unless the widest is new or gone.
        let same_lines = laid_as.max_width == most;
        let fast_partial = kept && same_lines && boxes.is_empty() && !laid_as.had_boxes;
        let (guess, max_reach, box_width) = if fast_partial {
            let unlaid = self.blocks.unlaid_range();
            let surviving_reach = if self.blocks.dropped_reach() < laid_as.max_reach {
                laid_as.max_reach
            } else {
                self.widest(0.0)
            };
            let guess = surviving_reach.max(least);
            let mut new_reach = 0.0_f32;
            if !unlaid.is_empty() {
                self.blocks.note_dirty_from(unlaid.start);
                for index in unlaid {
                    let block = &mut self.blocks.all_mut()[index];
                    shaper.bring(context, block, (guess, most), index == last)?;
                    new_reach = new_reach.max(block.reach());
                }
            }
            let max_reach = surviving_reach.max(new_reach);
            (guess, max_reach, max_reach.max(least))
        } else {
            self.blocks.note_dirty_from(0);
            let guess = self.widest(least);
            for (index, block) in self.blocks.all_mut().iter_mut().enumerate() {
                if !kept && let Some(stale) = block.laid.take() {
                    shaper.room = Some(stale.layout);
                }
                if same_lines && shaper.has_its_boxes(block) {
                    continue;
                }
                shaper.bring(context, block, (guess, most), index == last)?;
            }
            let max_reach = self.widest(0.0);
            (guess, max_reach, max_reach.max(least))
        };
        // A block that is in this box already stays as it is, and so do all whose
        // lines no box places.
        let placed = self
            .blocks
            .all()
            .iter()
            .find_map(|block| block.laid.as_ref())
            .is_some_and(|laid| laid.layout.is_placed_in_box());
        if placed {
            if fast_partial
                && box_width.to_bits() == laid_as.box_width.to_bits()
                && box_width.to_bits() == guess.to_bits()
            {
                let unlaid = self.blocks.unlaid_range();
                for block in &mut self.blocks.all_mut()[unlaid] {
                    block.place_read_lines();
                }
            } else {
                self.blocks.note_dirty_from(0);
                for (index, block) in self.blocks.all_mut().iter_mut().enumerate() {
                    shaper.bring(context, block, (box_width, most), index == last)?;
                    block.place_read_lines();
                }
            }
        }
        self.blocks.place();

        laid_as.max_width = most;
        laid_as.box_width = box_width;
        laid_as.max_reach = max_reach;
        laid_as.had_boxes = !boxes.is_empty();
        let size = Size::new(
            text_width(f64::from(box_width), min_width),
            self.blocks.all()[last].bottom(),
        );
        self.layout_validity = LayoutValidity::Whole(laid_as, size);
        Ok(())
    }

    /// The width of a box at least `least` wide that holds every line laid out.
    fn widest(&self, least: f32) -> f32 {
        self.blocks
            .all()
            .iter()
            .map(Block::reach)
            .fold(least, f32::max)
    }

    /// The text's style and size under `sizing`.
    fn resolve(
        &self,
        context: &mut TextContext,
        sizing: &TextSizing,
    ) -> Result<ResolvedStyle, TextMeasurementError> {
        let root = InlineSpan::from(TextSpan::styled("", self.style.clone()));
        let resolved = prepare(&root, Boxes::new(), sizing, context.spare_spans())?;
        context.keep_spans(resolved.spans);
        Ok(ResolvedStyle {
            style: resolved.default_style,
            font_size: resolved.font_size,
            answers: leased(resolved.answers),
        })
    }

    // ===== Measurement that commits nothing =====

    /// Asks `visit` for each of `blocks`, measured as a layout at `widths` would:
    /// from its layout where it has one that such a layout would keep, and from one
    /// made for the question otherwise.
    fn measure_blocks(
        &self,
        measurement: &mut TextMeasurement<'_>,
        widths: Option<Widths>,
        blocks: std::ops::Range<usize>,
        mut visit: impl FnMut(&ParagraphLayout),
    ) -> Result<(), TextMeasurementError> {
        measurement.context.note_lent();
        let sizing = measurement.sizing.selected(self.text_sizing.as_ref());
        let language = self.language.or(measurement.default_language);
        let fonts = TextPainter::font_key(measurement.context);
        let kept = match &self.layout_validity {
            LayoutValidity::Whole(with, _) | LayoutValidity::InPart(with) => {
                Some(with).filter(|with| with.stands_for(&fonts, &sizing, language))
            }
            LayoutValidity::No => None,
        };
        let fresh;
        let resolved_style = if let Some(with) = kept {
            sizing.retain_resolved(&with.resolved_style.answers);
            &with.resolved_style
        } else {
            fresh = self.resolve(measurement.context, &sizing)?;
            &fresh
        };
        let boxes = boxes_at(&self.text, &self.placeholders, measurement.placeholders)?;
        // Content widths are the same whatever width the lines were broken at.
        let reads = kept.is_some_and(|with| widths.is_none_or(|(_, most)| with.max_width == most));
        let widths = widths.unwrap_or((0.0, None));
        let mut shaper = Shaper {
            text: &self.text,
            resolved_style,
            text_align: self.text_align,
            text_direction: self.text_direction,
            language,
            font_weight_adjustment: self.font_weight_adjustment,
            boxes: &boxes,
            own_boxes: Boxes::new(),
            room: None,
        };
        let last = self.blocks.all().len() - 1;
        for index in blocks {
            let block = &self.blocks.all()[index];
            let has_its_boxes = shaper.has_its_boxes(block);
            if let Some(laid) = block.laid.as_ref().filter(|_| reads && has_its_boxes) {
                visit(&laid.layout);
                continue;
            }
            // A block with boxes of other sizes is broken again from the shaping it has.
            let before = block
                .laid
                .as_ref()
                .filter(|_| kept.is_some() && !has_its_boxes);
            let before = before.map(|laid| laid.layout.to_measure());
            let mut layout = shaper.lay_out(measurement.context, block, widths, before)?;
            layout.leave_last_line_out(index != last);
            visit(&layout);
            shaper.room = Some(layout);
        }
        Ok(())
    }

    /// The narrowest and the widest width the text takes: its widest unbreakable
    /// run, and its widest paragraph on one line.
    pub fn intrinsic_widths(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<(f64, f64), TextMeasurementError> {
        let (mut min, mut max) = (0.0_f64, 0.0_f64);
        self.measure_blocks(measurement, None, 0..self.blocks.all().len(), |layout| {
            let (narrow, wide) = layout.content_widths();
            (min, max) = (min.max(narrow), max.max(wide));
        })?;
        Ok((min, max))
    }

    /// The size a [`layout`](Self::layout) at these constraints would give, with
    /// the one there is left as it is.
    pub fn dry_size(
        &self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
    ) -> Result<Size<f64>, TextMeasurementError> {
        let widths = shaping_widths(min_width, max_width)?;
        let (mut reach, mut heights) = (widths.0, 0.0);
        self.measure_blocks(
            measurement,
            Some(widths),
            0..self.blocks.all().len(),
            |layout| {
                reach = reach.max(layout.reach());
                heights += layout.metrics().height;
            },
        )?;
        Ok(Size::new(text_width(f64::from(reach), min_width), heights))
    }

    /// The first baseline a [`layout`](Self::layout) at these constraints would
    /// give, with the one there is left as it is.
    pub fn dry_baseline(
        &self,
        measurement: &mut TextMeasurement<'_>,
        min_width: f64,
        max_width: f64,
        baseline: TextBaseline,
    ) -> Result<f64, TextMeasurementError> {
        let widths = shaping_widths(min_width, max_width)?;
        let mut first = 0.0;
        self.measure_blocks(measurement, Some(widths), 0..1, |layout| {
            first = first_baseline(layout, baseline);
        })?;
        Ok(first)
    }
}

/// Where `layout`'s first line has its `baseline`.
fn first_baseline(layout: &ParagraphLayout, baseline: TextBaseline) -> f64 {
    let metrics = layout.metrics();
    match baseline {
        TextBaseline::Alphabetic => metrics.alphabetic_baseline,
        TextBaseline::Ideographic => metrics.ideographic_baseline,
    }
}

/// Lays blocks of one text out, all as the same settings say.
struct Shaper<'a> {
    text: &'a str,
    resolved_style: &'a ResolvedStyle,
    text_align: TextAlign,
    text_direction: TextDirection,
    language: Option<TextLanguage>,
    font_weight_adjustment: i32,
    /// The boxes in the text, in its order,
    boxes: &'a [InlineBoxSpec],
    /// and those in the block asked of last, each at its byte in the block.
    own_boxes: Boxes,
    /// A layout nothing reads any more, whose buffers the next block is shaped into.
    room: Option<ParagraphLayout>,
}

impl Shaper<'_> {
    /// Lays `block`, the text's `last` or not, out at `widths`: anew where it has
    /// no layout, and otherwise only where they move its lines.
    fn bring(
        &mut self,
        context: &mut TextContext,
        block: &mut Block,
        widths: Widths,
        last: bool,
    ) -> Result<(), TextLayoutError> {
        if self.has_its_boxes(block) && block.move_to_widths(widths, last) {
            return Ok(());
        }
        let before = block.laid.take().map(|laid| laid.layout);
        let layout = self.lay_out(context, block, widths, before)?;
        block.take(layout, last);
        Ok(())
    }

    /// Whether `block` is laid out around the boxes in its text.
    fn has_its_boxes(&mut self, block: &Block) -> bool {
        self.take_boxes_of(block);
        block
            .laid
            .as_ref()
            .is_some_and(|laid| laid.layout.has_the_boxes(&self.own_boxes))
    }

    fn take_boxes_of(&mut self, block: &Block) {
        let bytes = block.text();
        let from = self.boxes.partition_point(|of| of.offset < bytes.start);
        let own = self.boxes[from..]
            .iter()
            .take_while(|of| of.offset < bytes.end)
            .map(|of| InlineBoxSpec {
                offset: of.offset - bytes.start,
                ..*of
            });
        self.own_boxes.clear();
        self.own_boxes.extend(own);
    }

    /// `block`'s text laid out at `(least, most)`, from `before` where that is its
    /// layout at other widths. Every line is in it.
    fn lay_out(
        &mut self,
        context: &mut TextContext,
        block: &Block,
        (min_width, max_width): Widths,
        before: Option<ParagraphLayout>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        self.take_boxes_of(block);
        let span = [(SharedText::from(&self.text[block.text()]), None)];
        context.relayout_unshared(
            &ParagraphSpec {
                spans: &span,
                inline_boxes: &self.own_boxes,
                default_style: self.resolved_style.style.as_ref(),
                font_size: self.resolved_style.font_size,
                font_weight_adjustment: self.font_weight_adjustment,
                max_width,
                min_width,
                text_align: self.text_align,
                line_height: None,
                direction: self.text_direction,
                language: self.language,
                max_lines: None,
                wrap: TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: TextIndent::None,
                max_height: None,
            },
            before.map(ReusableShaping::Shaping).or_else(|| {
                let room = self.room.take()?;
                Some(ReusableShaping::Buffers(room.into_buffers()))
            }),
        )
    }
}
