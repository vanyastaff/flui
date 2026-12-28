//! Shaping a paragraph on a UI runtime's [`TextContext`] (ADR-0416 §1).
//!
//! One ranged builder per paragraph: the defaults first, then each span's
//! style over its byte range. The result answers the paragraph's metrics,
//! and turns into the [`ShapedParagraph`] the display list carries, so the
//! paragraph paints from the shaping that measured it.

use std::borrow::Cow;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use super::caret::PlacedLines;
use super::glyph_fills::GlyphFills;
use super::inline_box::{self, InlineBoxSpec};
use super::line_ends::{Lines, lines_reach};
use super::shape_cache::{Held, KeptShaping, LentParagraph, Made, Shaping};
use super::stable_widths::{StableWidths, break_lines, steps_back};
use crate::display_list::{GenericFamily as Generic, ShapedFamily, SpanDescription};
use crate::display_list::{OwnFill, ShapedParagraph};

use crate::styling::Color;
use crate::text_boundaries::is_line_break;
use crate::typography::{FontStyle, OpenTypeTag, TextAlign, TextOverflow, TextStyle};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use parley::fontique::{Collection, FamilyId};
use parley::layout::{PositionedInlineBox, PositionedLayoutItem};
use parley::setting::{FontFeature, FontVariation, Tag};
use parley::style::{
    FontFamily, FontFamilyName, FontFeatures, FontStyle as ParleyFontStyle, FontVariations,
    FontWeight, GenericFamily, LineHeight, OverflowWrap, StyleProperty,
};
use parley::{Alignment, AlignmentOptions, BaseDirection, FontMetrics, Layout};
use smallvec::SmallVec;

use crate::text_layout::font_resolve::{Family, resolve_families};
use crate::text_layout::{SPARE_SPAN_TEXT, TextContext, TextLayoutError, TextLayoutResult};

mod box_rects;
mod cutting;
mod display;
mod kept_line;
mod label;
mod line_boxes;
mod line_ink;
mod shown;
mod text_box;
mod widths;
use cutting::{CutLine, Cutting};
pub(super) use display::InkBox;
pub(super) use kept_line::KeptLine;
pub(super) use label::Label;
use line_boxes::LineBoxes;
pub(crate) use line_ink::LineBand;
pub(super) use shown::Shows;
use shown::{Piece, ShownLine, standing};
use widths::Counted;
pub(crate) use widths::Moved;

/// What one paragraph is shaped from.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ParagraphSpec<'a> {
    /// The styled spans, in order; their texts concatenate to the paragraph.
    /// Each span's style is already merged over its ancestors'.
    pub spans: &'a [(String, Option<TextStyle>)],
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
    /// The lines the paragraph keeps; `None` or `Some(0)` keeps every line.
    /// Lines past it are dropped, and the metrics report `truncated`.
    pub max_lines: Option<usize>,
    /// Whether lines break at `max_width`, and not at hard breaks alone.
    pub wrap: bool,
    /// What is left out where the box is too narrow for a line or too low for
    /// one more, and what stands for it. The kept lines run past the box under
    /// `Visible` and `Clip` alike: whoever paints the paragraph clips it.
    pub overflow: TextOverflow,
    /// The greatest height of the box, in logical pixels, which an ellipsis
    /// keeps as many lines as end within, one at least; `None` or an infinite one is no limit.
    pub max_height: Option<f32>,
}

/// What stands for the text an ellipsis leaves out, in every script.
const ELLIPSIS: &str = "…";

impl<'a> ParagraphSpec<'a> {
    /// The paragraph of `spans`, drawn at `font_size` where a span names no size, in a box with no
    /// limits: every line is kept, and starts at the side `direction` says.
    #[must_use]
    pub const fn new(
        spans: &'a [(String, Option<TextStyle>)],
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
            max_lines: None,
            wrap: true,
            overflow: TextOverflow::Visible,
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

    /// Sets [`Self::max_lines`].
    #[must_use]
    pub fn max_lines(mut self, max_lines: impl Into<Option<usize>>) -> Self {
        self.max_lines = max_lines.into();
        self
    }

    /// Sets [`Self::wrap`].
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Sets [`Self::overflow`].
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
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
    fn ends_lines_at_breaks_alone(&self) -> bool {
        !self.wrap || (self.overflow.is_ellipsis() && self.max_lines == Some(1))
    }

    /// The width the lines of a new shaping are broken at: none for lines that are cut, which
    /// what they are made of is read from first.
    fn shaped_width(&self) -> Option<f32> {
        self.max_width
            .filter(|_| !self.overflow.is_ellipsis() && !self.ends_lines_at_breaks_alone())
    }

    /// Whether the height of the box says how many lines are kept.
    fn reads_height(&self) -> bool {
        self.overflow.is_ellipsis()
            && self.max_lines != Some(1)
            && (self.wrap
                || self
                    .spans
                    .iter()
                    .any(|(text, _)| text.contains(is_line_break)))
    }

    /// The same paragraph, with no height where it reads none: one cached layout answers for
    /// every height of its box.
    fn in_the_height_it_reads(&self) -> Self {
        Self {
            max_height: self
                .max_height
                .filter(|height| height.is_finite() && self.reads_height()),
            ..*self
        }
    }
}

/// A shaped, line-broken paragraph.
///
/// Measurement, paint and the caret queries (`caret`, `position_at`,
/// `boxes`, `line_metrics`, `word_boundary`) all read this one shaping. At another
/// width its size comes from sums over it, and its lines are placed once one of the
/// others reads where they stand (ADR-0491).
pub struct ParagraphLayout {
    /// The layout, its text and its spans, which a kept
    /// paragraph shares with the shape cache: an `Arc` and not an `Rc`, since the render object
    /// whose painter holds it moves between threads.
    pub(super) shaping: Arc<Shaping>,
    /// A painter's hold on the paragraph of the shape cache whose shaping it shares, for as long as it
    /// does, so that the cache knows what it holds alone. `None` where it shares none, in the kept
    /// paragraph itself and in a copy made [`to_measure`](Self::to_measure).
    lent: Option<LentParagraph>,
    pub(super) lines: KeptLines,
    alignment_width: f32,
    /// How the box's width places the lines; `None` where it places none, as in
    /// left-aligned, left-to-right text.
    alignment: Option<Alignment>,
    /// How many lines are kept at most, and whether there are any past them.
    max_lines: Option<NonZeroUsize>,
    dropped: bool,
    /// Whether its lines are the ones of that paragraph, so that it is painted as they were.
    stands_as_lent: bool,
    /// Whether lines break at the width of the box.
    wrap: bool,
    /// What cuts the lines to the box; `None` where no ellipsis does.
    pub(super) cutting: Option<Box<Cutting>>,
    /// Where the kept text ends: at the end of the last kept line (its hard
    /// break left out) when lines are dropped that no ellipsis stands for.
    /// Caret and hit queries never reach past it.
    pub(super) kept_text: usize,
    /// Where the kept lines and their clusters are painted, for the caret queries; built on the
    /// first one, which most text never gets.
    pub(super) placed: OnceLock<Box<PlacedLines>>,
    /// The widths that break the lines it has now.
    stable_widths: StableWidths,
    /// The lines, where they were counted and the shaping's layout has others.
    counted: Option<Box<Counted>>,
    /// Whether something has read where the lines stand. A flag and not a `OnceLock<()>`, which is a
    /// pointer wide where `std` has no futex, macOS among them.
    read: AtomicBool,
}

// A painter keeps its layout in its cache, and a render object holding the
// painter moves between threads.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ParagraphLayout>();
};

/// What a span was shaped with, for [`ShapedParagraph::describe_spans`].
#[derive(Clone, Debug)]
pub(super) struct ShapedSpan {
    len: usize,
    family: ShapedFamily,
    pub(super) weight: f32,
    italic: bool,
    size: Option<f32>,
}

impl ShapedSpan {
    /// What [`ShapedParagraph::describe_spans`] prints for this span, with
    /// `fill` where it is painted with another than the paragraph
    /// command's.
    fn description(&self, fill: Option<OwnFill>) -> SpanDescription {
        SpanDescription {
            len: self.len,
            family: self.family.clone(),
            weight: self.weight,
            italic: self.italic,
            size: self.size,
            fill,
        }
    }
}

/// What a paragraph's kept lines measure, read when they are broken and placed:
/// it stands until they are broken again, whatever is asked of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct KeptLines {
    /// How many are kept.
    count: usize,
    /// How far right the widest line reaches, its trailing whitespace left out.
    reach: f32,
    /// The widest line, justified text as wide as it is set.
    widest: f32,
    /// The lines' height, or one line box of the paragraph's line height when
    /// the layout has no line.
    pub(super) height: f32,
    /// The first line's.
    line_height: f32,
    alphabetic_baseline: f32,
    ideographic_baseline: f32,
    last_baseline: f32,
}

impl KeptLines {
    /// The first `count` lines of `layout`, the last of them cut as `cuts` says, which reach
    /// `reach`; a paragraph without a line stands `line_height` tall.
    fn of(
        layout: &Layout<Unpainted>,
        count: usize,
        cuts: &[CutLine],
        reach: f32,
        line_height: f32,
    ) -> Self {
        let mut kept = Self {
            count,
            reach,
            widest: if layout.is_empty() { 0.0 } else { reach },
            height: line_height,
            line_height,
            alphabetic_baseline: line_height * 0.8,
            ideographic_baseline: line_height,
            last_baseline: line_height * 0.8,
        };
        for (index, line) in standing(layout, count, cuts).enumerate() {
            if index == 0 {
                kept.line_height = line.height;
                kept.alphabetic_baseline = line.baseline;
                kept.ideographic_baseline = line.bottom;
            }
            kept.last_baseline = line.baseline;
            kept.height = line.below;
        }
        kept
    }

    /// These with the first line's ideographic baseline at the foot of its text, where `layout` has
    /// a box on the line: how low the box hangs says nothing of it. `boxes` are the ones that make
    /// its lines high, asked for there alone.
    fn at_the_foot_of_the_text(
        self,
        layout: &Layout<Unpainted>,
        cuts: &[CutLine],
        boxes: impl FnOnce() -> Option<LineBoxes>,
    ) -> Self {
        let line = layout.get(0).filter(line_boxes::has_box);
        let Some((line, boxes)) = line.and_then(|line| Some((line, boxes()?))) else {
            return self;
        };
        let cut = cuts.first().filter(|_| cuts.len() == self.count);
        let hidden = cut.and_then(|cut| cut.hidden.as_ref());
        let under = boxes.under_text(&line, hidden.map(|hidden| &hidden.bytes));
        Self {
            ideographic_baseline: self.alphabetic_baseline + under,
            ..self
        }
    }

    /// `lines` of the same text, every line of which has the first one's box;
    /// `None` when that many are as tall as no paragraph is.
    fn recounted(self, lines: &Lines) -> Option<Self> {
        Some(self.of_one_box(lines.kept, lines.reach)).filter(|lines| lines.height.is_finite())
    }

    /// `count` lines of the same text that reach `reach`, where every line has the
    /// first one's box.
    fn of_one_box(self, count: usize, reach: f32) -> Self {
        let tall = |count: usize| summed_height(std::iter::repeat_n(self.line_height, count));
        Self {
            count,
            reach,
            widest: reach,
            height: tall(count),
            last_baseline: tall(count.saturating_sub(1)) + self.alphabetic_baseline,
            ..self
        }
    }

    /// The baselines of the first and the last kept line.
    fn baselines(&self) -> (f32, f32) {
        (self.alphabetic_baseline, self.last_baseline)
    }

    /// The lines once `layout` is justified: a line's metrics say how wide its
    /// text is, and its clusters how wide it is set. The ones cut as `cuts` says end at
    /// hard breaks, and are not stretched.
    fn justified(self, layout: &Layout<Unpainted>, cuts: &[CutLine]) -> Self {
        let set = layout
            .lines()
            .take(self.count - cuts.len())
            .map(|line| ParagraphLayout::visible_line_width(&line));
        let cut = cuts.iter().map(|cut| cut.shown);
        Self {
            widest: set.chain(cut).fold(0.0_f32, f32::max),
            ..self
        }
    }
}

impl ParagraphLayout {
    /// How many lines the paragraph keeps.
    pub(crate) fn kept(&self) -> usize {
        self.lines.count
    }

    /// The paragraph's metrics, as its lines gave them when they were broken.
    ///
    /// Empty text lays out one empty line in the paragraph's font, so it
    /// reports the line box and baseline a line of text in that font has
    /// (flui-painting `ARCHITECTURE.md`, mapping decision 15). A layout with
    /// no line at all reports one line box of the paragraph's line height
    /// with the baseline at `0.8 ×` that height.
    #[must_use]
    pub fn metrics(&self) -> TextLayoutResult {
        let lines = &self.lines;
        TextLayoutResult {
            width: self.width(),
            height: f64::from(lines.height),
            line_count: lines.count.max(1),
            max_line_width: f64::from(lines.widest),
            alphabetic_baseline: f64::from(lines.alphabetic_baseline),
            ideographic_baseline: f64::from(lines.ideographic_baseline),
            truncated: self.is_truncated(),
        }
    }

    /// Whether some of the text is not shown: lines past the last kept one, or what an
    /// ellipsis stands for.
    fn is_truncated(&self) -> bool {
        self.dropped || self.cutting.as_ref().is_some_and(|cutting| cutting.hides())
    }

    /// The paragraph's width: the width of [`metrics`](Self::metrics).
    pub(crate) fn width(&self) -> f64 {
        f64::from(self.alignment_width)
    }

    /// How far right the widest line reaches, its trailing whitespace left out:
    /// the least width the lines need, whatever box they are placed in.
    pub(crate) fn reach(&self) -> f32 {
        self.lines.reach
    }

    /// Whether the width of its box places the paragraph's lines: whether it is
    /// laid out again for another box.
    pub(crate) fn is_placed_in_box(&self) -> bool {
        self.alignment.is_some()
    }

    /// Leaves the last line out of the paragraph, or takes it back. It is the
    /// empty line, never the only one, that the hard break the text ends in
    /// opens, and it is left out where the text goes on in another paragraph,
    /// whose first line it is. Whether that changed the lines, and so what the
    /// paragraph paints as.
    pub(crate) fn leave_last_line_out(&mut self, out: bool) -> bool {
        let Some(layout) = self.shaping.layout() else {
            // A label ends in no hard break.
            return false;
        };
        let counted = self.counted.as_ref().map(|counted| counted.total);
        let count = counted.unwrap_or(layout.len()) - usize::from(out);
        if count == self.lines.count {
            return false;
        }
        // An empty line reaches nowhere, so the widths stand.
        self.lines = if counted.is_some() {
            self.lines.of_one_box(count, self.lines.reach)
        } else {
            KeptLines {
                widest: self.lines.widest,
                // The first line stays, and with it the foot of its text.
                ideographic_baseline: self.lines.ideographic_baseline,
                ..KeptLines::of(layout, count, &[], self.lines.reach, self.lines.line_height)
            }
        };
        self.forget_lines();
        true
    }

    /// Lets go of what was read and painted of the lines, which now end or stand elsewhere. The
    /// shaping is the one it was, and so is the hold on the kept paragraph that shares it.
    fn forget_lines(&mut self) {
        self.stands_as_lent = false;
        self.placed = OnceLock::new();
    }

    /// The width a painting of the lines holds: the box's where it places
    /// them, and their own where it moves none, so that a painting outlives
    /// the box it was made in.
    pub(super) fn painted_width(&self) -> f32 {
        if self.alignment.is_some() {
            self.alignment_width
        } else {
            self.lines.reach
        }
    }

    /// Whether the shaping is of `paragraph`'s spans, span by span, with a box where each of its
    /// boxes stands.
    fn holds_whole(&self, paragraph: &ParagraphSpec<'_>) -> bool {
        self.shaping
            .has_boxes_at_the_places_of(paragraph.inline_boxes)
            && self.shaping.spans.len() == paragraph.spans.len()
            && self
                .shaping
                .spans
                .iter()
                .zip(paragraph.spans)
                .all(|(shaped, (text, _))| shaped.len == text.len())
            && paragraph
                .spans
                .iter()
                .try_fold(&*self.shaping.text, |rest, (text, _)| {
                    rest.strip_prefix(text.as_str())
                })
                .is_some_and(str::is_empty)
    }

    /// Whether the boxes in its text are `boxes`, each where that stands, as large and aligned
    /// as it is.
    pub(crate) fn has_the_boxes(&self, boxes: &[InlineBoxSpec]) -> bool {
        self.shaping.has_boxes_at_the_places_of(boxes)
            && self
                .shaping
                .layout()
                .is_none_or(|layout| inline_box::are_as(layout, boxes))
    }

    pub(super) fn visible_line_width(line: &parley::layout::Line<'_, Unpainted>) -> f32 {
        let advance: f32 = line
            .runs()
            .map(|run| run.clusters().map(|cluster| cluster.advance()).sum::<f32>())
            .sum();
        advance - line.metrics().hanging_advance
    }

    /// The paragraph's narrowest and widest widths: `(min, max)`, where min
    /// takes every soft break (the widest unbreakable run) and max takes
    /// none (the single-line width). Independent of the width it was broken
    /// at and of `max_lines`. Where an ellipsis may stand for some of the text, the
    /// narrowest has room for it, or for the whole text where that is narrower.
    #[must_use]
    pub fn content_widths(&self) -> (f64, f64) {
        if self.shaping.text.is_empty() {
            return (0.0, 0.0);
        }
        let (min, max) = self.shaping.content_widths;
        let ellipsis = self
            .cutting
            .as_ref()
            .map_or(0.0, |cutting| cutting.ellipsis_width);
        let min = min.max(ellipsis.min(max));
        (f64::from(min), f64::from(max))
    }

    /// The paragraph as the display list carries it: its kept lines' glyph
    /// runs, each naming its face by blob. It is as high as the metrics say, and
    /// as wide unless the lines sit at the left of the box whatever its width:
    /// then it is as wide as they are ([`ShapedParagraph::size`]).
    ///
    /// Every glyph takes the fill the paragraph is drawn with: the shaping has none.
    ///
    /// Lines use Parley's alignment in the allocated paragraph box. These
    /// same offsets and cluster advances are used by the caret queries.
    #[must_use]
    pub fn to_shaped(&self) -> ShapedParagraph {
        self.shaped_with(&GlyphFills::default(), None)
    }

    /// [`to_shaped`](Self::to_shaped) with the spans' glyphs painted as `fills` says, shared: a kept
    /// paragraph is built once for the fills it is first painted with and handed to every
    /// layout of it that paints alike.
    pub(crate) fn painted(&self, fills: &GlyphFills) -> Arc<ShapedParagraph> {
        let paint = || self.shaped_with(fills, None);
        match &self.lent {
            Some(lent) if self.stands_as_lent => lent.painted(fills, paint),
            _ => Arc::new(paint()),
        }
    }

    /// The glyphs of the paragraph spans `casts` names, as the shadow they
    /// cast draws them (ADR-0309 §3): in one colour. A glyph
    /// belongs to the span its cluster starts in, so spans that share a
    /// Parley run (they differ only in paint) still cast apart. `None` when
    /// no kept glyph is cast.
    pub(crate) fn silhouette(&self, casts: &dyn Fn(usize) -> bool) -> Option<ShapedParagraph> {
        let paragraph = self.shaped_with(&GlyphFills::default(), Some(casts));
        (!paragraph.glyphs.is_empty()).then_some(paragraph)
    }

    /// The span backgrounds over the kept lines: one
    /// rectangle per stretch of adjacent clusters on one line whose
    /// paragraph span `fill` gives the same colour, as tall as the line box
    /// (ADR-0309 §2). A hard break paints nothing. An ellipsis is asked for as the
    /// span after the last ([`ellipsis_span`](Self::ellipsis_span)).
    pub(crate) fn backgrounds(
        &self,
        fill: &dyn Fn(usize) -> Option<Color>,
    ) -> Vec<(Rect<f64>, Color)> {
        let ends = SpanEnds::of(&self.shaping.spans);
        let mut out: Vec<(Rect<f64>, Color)> = Vec::new();
        for line in self.shown_lines() {
            let mut open: Option<(f32, f32, Color)> = None;
            let mut close = |open: &mut Option<(f32, f32, Color)>| {
                if let Some((left, right, color)) = open.take() {
                    out.push((
                        Rect::from_ltrb(
                            f64::from(left),
                            f64::from(line.top),
                            f64::from(right),
                            f64::from(line.bottom),
                        ),
                        color,
                    ));
                }
            };
            for Piece {
                left, right, shows, ..
            } in line.pieces()
            {
                let span = match shows {
                    Shows::Cluster(cluster) if cluster.is_hard_line_break() => None,
                    Shows::Cluster(cluster) => ends.at(cluster.text_range().start),
                    Shows::Ellipsis(_) => Some(self.ellipsis_span()),
                };
                match (&mut open, span.and_then(fill)) {
                    (Some((_, open_right, open_color)), Some(color))
                        if *open_color == color && (*open_right - left).abs() < 1e-3 =>
                    {
                        *open_right = right;
                    }
                    (_, Some(color)) => {
                        close(&mut open);
                        open = Some((left, right, color));
                    }
                    (_, None) => close(&mut open),
                }
            }
            close(&mut open);
        }
        out
    }

    /// The span an ellipsis is asked for as: the one after the paragraph's last. It is
    /// painted as the root is, whose style no span of the text need have.
    fn ellipsis_span(&self) -> usize {
        self.shaping.spans.len()
    }

    /// How much lower than the line's baseline the first glyph has it in a line of its own face,
    /// in pixels: nothing where the first family of the text draws it.
    ///
    /// A line is the first family's, with its ascent and its descent centred in the line's height,
    /// whichever face a character comes from (ADR-0505).
    pub(crate) fn first_glyph_drop(&self) -> f32 {
        // The shaping's own lines: which face draws a glyph is the same at every width.
        let layout = match (self.shaping.layout(), self.shaping.label()) {
            (Some(layout), _) => layout,
            (None, label) => return label.map_or(0.0, |label| label.drop),
        };
        // A line has its runs as they are seen; the first of the text may be another. A box is a
        // run that no face draws.
        let is_drawn = |start| !inline_box::is_at(layout, &self.shaping.text, start);
        let first = layout.lines().find_map(|line| {
            line.runs()
                .filter(|run| is_drawn(run.text_range().start))
                .min_by_key(|run| run.text_range().start)
        });
        first
            .zip(layout.root_span_metrics())
            .map_or(0.0, |(run, line)| {
                let face = run.font_metrics();
                ((face.ascent - face.descent) - (line.ascent - line.descent)) / 2.0
            })
    }

    /// The stretches of the kept lines a decoration is drawn along
    /// (ADR-0310 §3): adjacent clusters on one line that `decorate` gives
    /// the same value, joined into one stretch, with the line's trailing
    /// whitespace and hard breaks left out. A stretch takes the decoration
    /// metrics of its largest run, so a fallback face inside decorated text
    /// does not step the line.
    pub(crate) fn decorated_stretches<V: Copy + PartialEq>(
        &self,
        decorate: &dyn Fn(ClusterSite) -> Option<V>,
    ) -> Vec<DecoratedStretch<V>> {
        let ends = SpanEnds::of(&self.shaping.spans);
        let mut out: Vec<DecoratedStretch<V>> = Vec::new();
        for (index, line) in self.shown_lines().enumerate() {
            let baseline = f64::from(line.baseline);
            let trailing = self.trailing_whitespace_start(line.line.text_range());
            let mut open: Option<(DecoratedStretch<V>, f32)> = None;
            for Piece {
                left, right, shows, ..
            } in line.pieces()
            {
                let (site, face) = match shows {
                    Shows::Cluster(cluster) => {
                        let text = cluster.text_range();
                        let text_start = text.start;
                        let span = ends.at(text.start).filter(|_| text.start < trailing);
                        let site = span.map(|span| ClusterSite { span, text });
                        // No line is drawn through a box, which has no face to say where.
                        let face =
                            (!self.shaping.has_box_at(text_start)).then(|| cluster.face_at_size());
                        (site, face)
                    }
                    Shows::Ellipsis(hidden) => {
                        let site = ClusterSite {
                            span: self.ellipsis_span(),
                            text: hidden.clone(),
                        };
                        (Some(site), self.ellipsis_face_at_size())
                    }
                };
                let value = site.and_then(decorate).zip(face);
                match (&mut open, value) {
                    (Some((stretch, largest)), Some((value, (size, face))))
                        if stretch.value == value
                            && (stretch.right - f64::from(left)).abs() < 1e-3 =>
                    {
                        stretch.right = f64::from(right);
                        if size > *largest {
                            *largest = size;
                            stretch.metrics = DecorationMetrics::of(&face, size);
                        }
                    }
                    (_, Some((value, (size, face)))) => {
                        out.extend(open.take().map(|(stretch, _)| stretch));
                        open = Some((
                            DecoratedStretch {
                                left: f64::from(left),
                                right: f64::from(right),
                                line: index,
                                baseline,
                                metrics: DecorationMetrics::of(&face, size),
                                value,
                            },
                            size,
                        ));
                    }
                    (_, None) => out.extend(open.take().map(|(stretch, _)| stretch)),
                }
            }
            out.extend(open.take().map(|(stretch, _)| stretch));
        }
        out
    }

    /// The size of the run the ellipsis is set in, and what its face reports there.
    fn ellipsis_face_at_size(&self) -> Option<(f32, FontMetrics)> {
        let run = self
            .cutting
            .as_deref()?
            .ellipsis
            .lines()
            .next()?
            .glyph_runs()
            .next()?;
        Some((run.font_size(), run.font_metrics()))
    }

    /// Where the whitespace a line ends with starts, in the shaped text: a
    /// decoration is not drawn under the spaces and break a line hangs past
    /// its end. No-break spaces are not trailing whitespace.
    fn trailing_whitespace_start(&self, line: std::ops::Range<usize>) -> usize {
        let Some(text) = self.shaping.text.get(line.clone()) else {
            return line.end;
        };
        let kept = text.trim_end_matches(|c: char| {
            c.is_whitespace() && !matches!(c, '\u{00A0}' | '\u{2007}' | '\u{202F}')
        });
        line.start + kept.len()
    }

    /// Whether its line is held as a label (ADR-0533).
    pub(crate) fn is_label(&self) -> bool {
        self.shaping.is_label()
    }

    /// Holds its layout in buffers that fit it, where they may be longer and nothing else holds
    /// them.
    pub(super) fn fit(&mut self) {
        if self.shaping.room > 0
            && let Some(shaping) = Arc::get_mut(&mut self.shaping)
        {
            drop(shaping.fit());
        }
    }

    /// What stands with the shaping in the shape cache, where it shares a kept paragraph's.
    pub(super) fn kept_shaping(&self) -> Option<Arc<KeptShaping>> {
        self.lent.as_ref().map(LentParagraph::shaping)
    }

    /// A copy to measure in other boxes, which shares the shaping: its lines are counted where
    /// this paragraph's are, and it was painted as nothing.
    pub(crate) fn to_measure(&self) -> Self {
        Self {
            shaping: Arc::clone(&self.shaping),
            lent: None,
            lines: self.lines,
            alignment_width: self.alignment_width,
            alignment: self.alignment,
            max_lines: self.max_lines,
            wrap: self.wrap,
            cutting: self.cutting.clone(),
            dropped: self.dropped,
            stands_as_lent: false,
            kept_text: self.kept_text,
            placed: OnceLock::new(),
            stable_widths: self.stable_widths,
            counted: self
                .counted
                .as_deref()
                .map(|counted| Box::new(counted.to_measure())),
            read: AtomicBool::new(false),
        }
    }

    /// A copy of this paragraph that shares its shaping and is painted as `lent` is: the shape
    /// cache's for a painter, or a painter's own once the cache keeps it. Its lines
    /// [`stand`](Self::stand): the caret and line queries are built again on the copy's
    /// first use.
    pub(super) fn sharing(&self, lent: LentParagraph) -> Self {
        Self {
            lent: Some(lent),
            stands_as_lent: true,
            ..self.to_measure()
        }
    }
}

/// Where each span of a shaped text ends.
struct SpanEnds(Vec<usize>);

impl SpanEnds {
    fn of(spans: &[ShapedSpan]) -> Self {
        let mut end = 0_usize;
        Self(
            spans
                .iter()
                .map(|span| {
                    end = end.saturating_add(span.len);
                    end
                })
                .collect::<Vec<usize>>(),
        )
    }

    /// The span byte `byte` of the text belongs to.
    fn at(&self, byte: usize) -> Option<usize> {
        let index = self.0.partition_point(|&end| end <= byte);
        (index < self.0.len()).then_some(index)
    }
}

/// What a decoration may be drawn along, as
/// [`ParagraphLayout::decorated_stretches`] asks about it: a cluster, or an ellipsis.
#[derive(Clone, Debug)]
pub(crate) struct ClusterSite {
    /// The paragraph span the cluster belongs to; for an ellipsis the one after the last.
    pub(crate) span: usize,
    /// The text it is, or stands for.
    pub(crate) text: std::ops::Range<usize>,
}

impl ClusterSite {
    /// Whether `range` of the text holds some of its own.
    pub(crate) fn is_in(&self, range: &std::ops::Range<usize>) -> bool {
        self.text.start < range.end && range.start < self.text.end
    }
}

/// One stretch of one line a decoration is drawn along, in the paragraph's
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecoratedStretch<V> {
    pub(crate) left: f64,
    pub(crate) right: f64,
    /// Which of the kept lines it is on.
    pub(crate) line: usize,
    /// The line's baseline.
    pub(crate) baseline: f64,
    pub(crate) metrics: DecorationMetrics,
    pub(crate) value: V,
}

/// Where a decoration line lies, from the baseline, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinePlacement {
    /// The line's top edge.
    pub(crate) top: f64,
    pub(crate) thickness: f64,
}

/// Where a run's font puts its decoration lines (ADR-0310 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecorationMetrics {
    pub(crate) underline: LinePlacement,
    /// At the ascent, as thick as the underline.
    pub(crate) overline: LinePlacement,
    pub(crate) line_through: LinePlacement,
}

impl DecorationMetrics {
    /// The decoration lines of a run of `size` whose font reports `metrics`.
    ///
    /// Parley fills in what a font does not report with HarfBuzz's defaults, in
    /// pixels: an underline an eighteenth of an em thick, that far below the
    /// baseline, and a line-through that thick at half the ascent. The values
    /// are trusted only within an em of the baseline and with a thickness up to
    /// a quarter em. A font that reports more, or a non-finite value, gets the
    /// default underline and a line-through centred half an x-height above the
    /// baseline.
    pub(crate) fn of(metrics: &parley::FontMetrics, size: f32) -> Self {
        let em = f64::from(size).max(0.0);
        let fallback = em / 18.0;
        let thickness = |size: f32| {
            let size = f64::from(size);
            (size.is_finite() && size > 0.0 && size <= em / 4.0).then_some(size)
        };
        // The font's offsets are y up, to the line's top edge.
        let top = |offset: f32, range: std::ops::RangeInclusive<f64>| {
            let offset = f64::from(offset);
            (offset.is_finite() && range.contains(&offset)).then_some(-offset)
        };
        let placed = |top: Option<f64>, thickness: Option<f64>| {
            Some(LinePlacement {
                top: top?,
                thickness: thickness?,
            })
        };
        let underline = placed(
            top(metrics.underline_offset, -em..=0.0),
            thickness(metrics.underline_size),
        )
        .unwrap_or(LinePlacement {
            top: fallback,
            thickness: fallback,
        });
        let line_through = placed(
            top(metrics.strikethrough_offset, 0.0..=em),
            thickness(metrics.strikethrough_size),
        )
        .unwrap_or_else(|| {
            let x_height = metrics
                .x_height
                .map(f64::from)
                .filter(|height| height.is_finite() && (0.0..=em).contains(height))
                .unwrap_or(em * 0.5);
            LinePlacement {
                top: -(x_height / 2.0) - underline.thickness / 2.0,
                thickness: underline.thickness,
            }
        });
        let ascent = f64::from(metrics.ascent);
        let ascent = if ascent.is_finite() && (0.0..=em * 2.0).contains(&ascent) {
            ascent
        } else {
            em * 0.8
        };
        Self {
            underline,
            overline: LinePlacement {
                top: -ascent,
                thickness: underline.thickness,
            },
            line_through,
        }
    }
}

impl fmt::Debug for ParagraphLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParagraphLayout")
            .field("text", &self.shaping.text)
            .field("lines", &self.lines.count)
            .finish_non_exhaustive()
    }
}

/// The width lines break at under `max_width`, as Parley takes it.
fn break_width(max_width: Option<f32>) -> f32 {
    max_width.unwrap_or(f32::MAX)
}

/// The lines a paragraph keeps at most; no limit where it is asked for none of them.
fn line_limit(max_lines: Option<usize>) -> Option<NonZeroUsize> {
    max_lines.and_then(NonZeroUsize::new)
}

/// Lines `line_heights` tall one below the other, as Parley adds them up.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a height in logical pixels, which Parley answers in `f32`"
)]
fn summed_height(line_heights: impl Iterator<Item = f32>) -> f32 {
    line_heights.map(f64::from).sum::<f64>() as f32
}

/// Whether no span of `paragraph` gives the line it is on a box of its own but by the
/// font of its glyphs: they set one line height, and one that holds hard breaks alone,
/// which have no glyph, is laid out as the nearest one before it that has some or as any
/// after it.
fn set_one_line_box(paragraph: &ParagraphSpec<'_>) -> bool {
    let height = |style: Option<&TextStyle>| {
        let of = |style: Option<&TextStyle>| style.and_then(TextStyle::height);
        of(style).or_else(|| of(paragraph.default_style))
    };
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

/// Where `text[..end]` ends without the hard breaks it ends with.
fn trim_hard_breaks(text: &str, end: usize) -> usize {
    text[..end].trim_end_matches(is_line_break).len()
}

/// The alignment that places `spec`'s lines by the width of its box, or `None`
/// when that width places none of them, whatever it is.
fn placing_alignment(layout: &Layout<Unpainted>, spec: &ParagraphSpec<'_>) -> Option<Alignment> {
    let alignment = match spec.text_align.resolve(spec.direction) {
        TextAlign::Left | TextAlign::Start => Alignment::Left,
        TextAlign::Right | TextAlign::End => Alignment::Right,
        TextAlign::Center => Alignment::Center,
        TextAlign::Justify => Alignment::Justify,
    };
    // A left-aligned line of an LTR paragraph sits at its indent whatever width it is
    // aligned in (Parley's `alignment::align`), and the breaking that shaped it aligned it
    // to `Start`, which is `Left` there: breaking again would move nothing. The base
    // direction is the spec's, which `shape_spans` sets.
    (alignment != Alignment::Left || layout.is_rtl()).then_some(alignment)
}

/// How long Parley may take a line of a layout broken at `width` but for those after the first
/// `above`, which run to their hard breaks: it refuses a line longer than the layout.
pub(super) fn longest_line(width: f32, above: usize) -> f32 {
    if above == usize::MAX {
        width
    } else {
        f32::INFINITY
    }
}

/// Breaks `layout` into lines at `width`, but for those after the first `above`, which end at hard
/// breaks alone, and places them as `aligned` says: how, and by how wide a box.
///
/// The shaped clusters are reused: this repeats line breaking, not shaping. Parley aligns the
/// lines when the breaker finishes, so the alignment is set first.
fn break_above(
    layout: &mut Layout<Unpainted>,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
) {
    if let Some((alignment, _)) = aligned {
        layout.set_alignment(alignment, AlignmentOptions::default());
    }
    let mut breaker = layout.break_lines();
    breaker
        .state_mut()
        .set_layout_max_advance(longest_line(width, above));
    breaker.state_mut().set_line_max_advance(width);
    for broken in 0_usize.. {
        if broken == above {
            breaker.state_mut().set_line_max_advance(f32::MAX);
        }
        if breaker.break_next().is_none() {
            break;
        }
        // Confines Parley's public line-width escape hatch to allocation alignment.
        if let Some((_, box_width)) = aligned {
            breaker.set_prior_line_width(box_width);
        }
    }
    breaker.finish();
}

/// How wide a paragraph is whose lines reach `reach` in a box between `min_width` and
/// `box_width` wide: a letter wider than the box it is wrapped in makes it as wide, and a line
/// that is not broken at the box leaves it.
fn allocated(min_width: f32, box_width: f32, reach: f32, wraps: bool) -> f32 {
    min_width.max(if wraps { reach } else { reach.min(box_width) })
}

/// What Parley takes for the brush a span is painted with: nothing. A fill moves no
/// glyph, so it is given to a painting (`GlyphFills`) and never to the shaper, which
/// splits the runs of a line at each brush.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Unpainted;

/// The buffers of a layout nothing reads any more, to shape another text into.
pub(crate) struct ShapingBuffers(Arc<Shaping>);

impl ParagraphLayout {
    /// What of the layout another text is shaped into.
    pub(crate) fn into_buffers(self) -> ShapingBuffers {
        ShapingBuffers(self.shaping)
    }
}

/// What an earlier shaping leaves the next one.
pub(crate) enum Dropped {
    /// The buffers of a layout, to shape into.
    Buffers(ShapingBuffers),
    /// The shaping of a layout, of the text and settings the next one has but for its box and on the
    /// same fonts, to break into lines there.
    Shaping(ParagraphLayout),
}

/// What a layout is asked for, which says how its lines are held (ADR-0533 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// To answer a question, or for a text whose next box may well break it.
    Measure,
    /// To stand in its box and be painted there.
    Commit,
}

/// What a paragraph is laid out from.
enum Start {
    /// Its spans, to be shaped: into the buffers of a layout of others, where one is given.
    Spans {
        room: Option<Arc<Shaping>>,
        /// Whether they were shaped before into a label, which a box or its rules need the lines of.
        again: bool,
    },
    /// A layout of it in another box.
    Lines(ParagraphLayout),
    /// A layout of its text whose lines are ended or placed by other rules than its own, or
    /// around boxes of other sizes, so that it takes the shaping alone.
    Shaping(ParagraphLayout),
}

impl Start {
    /// The spans of a label that does not answer.
    const AGAIN: Self = Self::Spans {
        room: None,
        again: true,
    };

    fn spans(room: Option<Arc<Shaping>>) -> Self {
        Self::Spans { room, again: false }
    }

    /// What `paragraph` is laid out from, given `before`.
    fn of(paragraph: &ParagraphSpec<'_>, before: Option<Dropped>) -> Self {
        match before {
            Some(Dropped::Shaping(layout)) if layout.holds_whole(paragraph) => {
                if layout.is_label() {
                    Self::AGAIN
                } else if layout.has_the_boxes(paragraph.inline_boxes) {
                    Self::Lines(layout)
                } else {
                    Self::Shaping(layout)
                }
            }
            Some(Dropped::Shaping(layout)) => Self::spans(Some(layout.shaping)),
            Some(Dropped::Buffers(buffers)) => Self::spans(Some(buffers.0)),
            None => Self::spans(None),
        }
    }
}

/// The lines a shaping broken for a box keeps.
struct Kept {
    count: usize,
    /// Whether there are more.
    dropped: bool,
    /// How far right the widest of them reaches.
    reach: f32,
    /// Where their text ends.
    text: usize,
    /// The widths that break the same ones.
    stable_widths: StableWidths,
}

impl Kept {
    /// The lines `paragraph` keeps of `shaped`, broken at `width`, as it is at `stable_widths`.
    fn of(
        paragraph: &ParagraphSpec<'_>,
        shaped: &Shaping,
        width: f32,
        stable_widths: StableWidths,
        justified: bool,
    ) -> Self {
        let (layout, text) = (shaped.laid_out(), &shaped.text);
        let whole = layout.len();
        let count = line_limit(paragraph.max_lines).map_or(whole, |limit| limit.get().min(whole));
        let last = count.checked_sub(1).and_then(|last| layout.get(last));
        let reach = lines_reach(layout, text, count, width, justified);
        Self {
            count,
            dropped: count < whole,
            reach: reach.width,
            text: match last {
                Some(last) if count < whole => trim_hard_breaks(text, last.text_range().end),
                _ => text.len(),
            },
            stable_widths: if reach.of_box {
                StableWidths::only(width)
            } else {
                stable_widths
            },
        }
    }
}

impl Shaping {
    /// Whether a cluster moves the pen back: one spaced closer than it is wide. A line
    /// edge shapes the clusters beside it on their own, so where letters are set closer
    /// than the font sets them each breaking is asked; otherwise the shaping is, once.
    pub(super) fn steps_back(&self) -> bool {
        if self.set_closer {
            return self.layout().is_some_and(steps_back);
        }
        self.steps_back
            .get_or_init(|| self.layout().is_some_and(steps_back))
    }
}

/// Whether some of `paragraph` is set closer than its font sets it.
fn sets_closer(paragraph: &ParagraphSpec<'_>) -> bool {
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

fn validate_request(paragraph: &ParagraphSpec<'_>) -> Result<(), TextLayoutError> {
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
        for spacing in [style.letter_spacing(), style.word_spacing()]
            .into_iter()
            .flatten()
        {
            if !(spacing as f32).is_finite() {
                return Err(TextLayoutError::InvalidSpacing { spacing });
            }
        }
    }
    Ok(())
}

/// Refuses a layout whose metrics or lines are not finite.
fn validate_lines(paragraph: &ParagraphLayout) -> Result<(), TextLayoutError> {
    let lines = &paragraph.lines;
    let (min, max) = paragraph.shaping.content_widths;
    let finite = [min, max].into_iter().all(f32::is_finite)
        && [
            paragraph.alignment_width,
            lines.reach,
            lines.widest,
            lines.height,
            lines.alphabetic_baseline,
            lines.ideographic_baseline,
        ]
        .into_iter()
        .all(f32::is_finite)
        && paragraph.shaping.laid_out().lines().all(|line| {
            let metrics = line.metrics();
            [
                metrics.line_height,
                metrics.baseline,
                metrics.offset,
                metrics.advance,
                metrics.hanging_advance,
                metrics.inline_min_coord,
                metrics.inline_max_coord,
                metrics.block_min_coord,
                metrics.block_max_coord,
                metrics.content_block_min_coord,
                metrics.content_block_max_coord,
                metrics.indent,
            ]
            .into_iter()
            .all(f32::is_finite)
        });
    finite
        .then_some(())
        .ok_or(TextLayoutError::NonFiniteGeometry)
}

/// Refuses a layout that places a glyph or a box nowhere finite. Asked of a new shaping, and of
/// one whose boxes have other sizes, alone: breaking it again moves the clusters between the
/// lines and shapes only the ones at
/// a line's edge anew, in the same faces and sizes, and [`validate_lines`] still
/// refuses a line whose advance or place is not finite.
fn validate_items(paragraph: &ParagraphLayout) -> Result<(), TextLayoutError> {
    let finite = paragraph
        .shaping
        .laid_out()
        .lines()
        .flat_map(|line| line.items())
        .all(|item| match item {
            PositionedLayoutItem::GlyphRun(run) => {
                run.baseline().is_finite()
                    && run.advance().is_finite()
                    && run.positioned_glyphs().all(|glyph| {
                        glyph.x.is_finite() && glyph.y.is_finite() && glyph.advance.is_finite()
                    })
            }
            PositionedLayoutItem::InlineBox(placed) => {
                let PositionedInlineBox {
                    x,
                    y,
                    width,
                    height,
                    ..
                } = placed;
                [x, y, width, height].into_iter().all(f32::is_finite)
            }
        });
    finite
        .then_some(())
        .ok_or(TextLayoutError::NonFiniteGeometry)
}

impl TextContext {
    /// Shapes and line-breaks `paragraph` on this context's fonts.
    pub fn shape(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        self.relayout(paragraph, None, Purpose::Measure)
    }

    /// [`shape`](Self::shape), given `before`: a layout the caller no longer reads.
    ///
    /// A box changes only where the lines break and what an ellipsis stands
    /// for, so a [`Dropped::Shaping`] is broken into lines at the new width instead of
    /// the spans being shaped again (but those of a label, which has no lines to break), as Skia's paragraph breaks its shaped runs
    /// again at a new width, and keeps its lines where that width is one of
    /// their [`StableWidths`]; a shaping the shape cache still holds is copied
    /// first, which costs far less than shaping it. A layout of other spans gives its
    /// buffers to the shaping. A text the shape
    /// cache holds in another box, or with its lines ended and placed by other rules, is
    /// laid out from there the same way.
    pub(crate) fn relayout(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<Dropped>,
        purpose: Purpose,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        let paragraph = &paragraph.in_the_height_it_reads();
        // A paragraph laid out before from the same spec, on the same fonts,
        // shares that layout (`shape_cache`).
        let generation = self.fonts().generation();
        let (slots, held) = self.shape_cache.find(generation, paragraph);
        let (min_width, max_width) = (paragraph.min_width, paragraph.max_width);
        let before = match before {
            // Left by a measurement in another box, or in one the cache has let go of since.
            Some(Dropped::Shaping(mut label))
                if label.is_label()
                    && label.holds_whole(paragraph)
                    && !matches!(held, Held::Paragraph(_)) =>
            {
                match label.move_to_box(min_width, max_width, paragraph.max_height) {
                    Moved::Nothing => return Ok(label),
                    Moved::Lines => {
                        self.shape_cache
                            .offer(slots, paragraph, Made::Moved, &mut label);
                        return Ok(label);
                    }
                    Moved::Unknown => {}
                }
                Some(Dropped::Shaping(label))
            }
            before => before,
        };
        let (start, made) = match (Start::of(paragraph, before), held) {
            // Its own lines answer every box; the label alone would be shaped again for the next
            // one that breaks it.
            (start @ Start::Lines(_), Held::Paragraph(kept))
                if kept.is_label() && !self.shape_cache.has_lines_of(slots, paragraph) =>
            {
                return self.lay_out(paragraph, start, purpose);
            }
            (_, Held::Paragraph(kept)) => return Ok(kept),
            (start @ Start::Spans { .. }, Held::Nothing) => (start, Made::Shaped),
            (Start::Spans { .. }, Held::InAnotherBox(mut kept)) => {
                match kept.move_to_box(min_width, max_width, paragraph.max_height) {
                    // The cache holds these lines as they are.
                    Moved::Nothing => return Ok(kept),
                    Moved::Lines => {
                        self.shape_cache
                            .offer(slots, paragraph, Made::Moved, &mut kept);
                        return Ok(kept);
                    }
                    Moved::Unknown if kept.is_label() => (Start::AGAIN, Made::ShapedAgain),
                    Moved::Unknown => (Start::Lines(kept), Made::Moved),
                }
            }
            (Start::Spans { .. }, Held::ByOtherRules(kept)) if kept.is_label() => {
                (Start::AGAIN, Made::ShapedAgain)
            }
            (Start::Spans { .. }, Held::ByOtherRules(kept)) => (Start::Shaping(kept), Made::Moved),
            (start, _) => (start, Made::Moved),
        };
        let mut layout = self.lay_out(paragraph, start, purpose)?;
        self.shape_cache.offer(slots, paragraph, made, &mut layout);
        Ok(layout)
    }

    /// [`relayout`](Self::relayout) of a paragraph that no other shares, a block of a
    /// text laid out in blocks: it is neither looked for among the kept paragraphs
    /// nor offered to them, so typing in a long text pushes no label out.
    pub(crate) fn relayout_unshared(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<Dropped>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        let paragraph = &paragraph.in_the_height_it_reads();
        self.lay_out(paragraph, Start::of(paragraph, before), Purpose::Measure)
    }

    /// Lays out `paragraph`, a valid request, from `start`.
    fn lay_out(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        start: Start,
        purpose: Purpose,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        let box_width = break_width(paragraph.max_width);
        let mut broken = None;
        let mut cutting = None;
        let shaped_anew = matches!(start, Start::Spans { .. });
        // Whether the boxes in the text have other sizes than the layout this one is made from has,
        // and the ellipsis that one is cut beside.
        let (mut has_new_boxes, mut ellipsis) = (false, None);
        // How many lines of the layout this one is made from end inside a word.
        let mut parted = 0;
        // Whether the text has had more than one line that stand in no layout.
        let mut was_counted = false;
        let mut shaping = match start {
            Start::Spans { room, again } => {
                let mut shaping = self.shape_spans(paragraph, room, purpose)?;
                if again {
                    Arc::make_mut(&mut shaping).has_broken = true;
                }
                shaping
            }
            Start::Lines(before) => {
                // Counted lines stand in no layout: this one was broken at a width before theirs.
                broken = Some((before.stable_widths, before.counted.is_none()));
                was_counted = before
                    .counted
                    .as_ref()
                    .is_some_and(|counted| counted.total > 1);
                cutting = before.cutting;
                parted = before.shaping.words_parted();
                before.shaping
            }
            Start::Shaping(kept) => {
                let ParagraphLayout {
                    shaping: mut held,
                    cutting: kept_cutting,
                    ..
                } = kept;
                parted = held.words_parted();
                let shaped = Arc::make_mut(&mut held);
                if paragraph.overflow.is_ellipsis() && kept_cutting.is_none() {
                    // Read without the units an ellipsis may hide.
                    shaped.ends = OnceLock::new();
                }
                has_new_boxes = shaped.take_boxes(paragraph.inline_boxes)?;
                // The same text is cut beside the same ellipsis.
                ellipsis = kept_cutting.map(|cutting| (cutting.ellipsis, cutting.ellipsis_width));
                // As `shape_spans` leaves it.
                let layout = shaped.layout_mut();
                layout.set_alignment(Alignment::Start, AlignmentOptions::default());
                // Wrapped lines are broken where they are cut, and what the cut reads of them
                // before is the same of any lines.
                if paragraph.ends_lines_at_breaks_alone() || !paragraph.overflow.is_ellipsis() {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.rebroken += 1;
                    }
                    layout.break_all_lines(paragraph.shaped_width());
                }
                held
            }
        };
        if paragraph.overflow.is_ellipsis() && cutting.is_none() {
            let (ellipsis, width) = match ellipsis {
                Some(ellipsis) => ellipsis,
                None => self.ellipsis(paragraph)?,
            };
            cutting = Some(Box::new(Cutting::new(paragraph, &shaping, ellipsis, width)));
        }
        // One that others share stays with them as it is.
        let is_own = Arc::strong_count(&shaping) == 1;
        let shaped = Arc::make_mut(&mut shaping);
        // `before` was aligned as `paragraph` is, which the alignment below sets
        // again for the new lines.
        let alignment = placing_alignment(shaped.laid_out(), paragraph);
        let justified = alignment == Some(Alignment::Justify);
        let kept = if let Some(cutting) = &mut cutting {
            let max_lines = line_limit(paragraph.max_lines);
            let text = Arc::clone(&shaped.text);
            let text = &*text;
            cutting.set_height(paragraph.max_height);
            let hard = cutting.cut_hard_lines(shaped.laid_out(), text, box_width, max_lines);
            #[cfg(any(test, feature = "testing"))]
            {
                self.rebroken += u64::from(hard.is_none() && !shaped_anew);
            }
            let lines = hard.unwrap_or_else(|| {
                let layout = shaped.layout_mut();
                cutting.break_lines(layout, text, box_width, max_lines, justified)
            });
            Kept {
                count: lines.kept,
                dropped: lines.total > lines.kept,
                reach: lines.reach,
                text: cutting.kept_text(text, &lines),
                stable_widths: lines.stable(box_width),
            }
        } else {
            let width = break_width(paragraph.shaped_width());
            let placed = broken
                .as_mut()
                .is_some_and(|(stable_widths, placed)| *placed && stable_widths.move_to(width));
            let stable_widths = match broken {
                None => StableWidths::of(shaped.laid_out(), width),
                Some((stable_widths, _)) if placed => stable_widths,
                Some((stable_widths, _)) => {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.rebroken += 1;
                    }
                    let steps_back = shaped.steps_back();
                    let (layout, em) = (shaped.layout_mut(), paragraph.font_size);
                    break_lines(layout, stable_widths, width, em, steps_back)
                }
            };
            Kept::of(paragraph, shaped, width, stable_widths, justified)
        };
        let wraps = paragraph.wrap && cutting.is_none();
        let alignment_width = allocated(paragraph.min_width, box_width, kept.reach, wraps);
        // Lines that end at hard breaks alone are cut where they are placed by the text they
        // show, and stay where the shaping put them.
        if let Some(alignment) = alignment
            && !cutting.as_ref().is_some_and(|cutting| cutting.is_hard())
        {
            // The last line of a cut text runs on to its hard break.
            let (width, above) = match &cutting {
                Some(_) => (box_width, kept.count.saturating_sub(1)),
                None => (break_width(paragraph.shaped_width()), usize::MAX),
            };
            let aligned = Some((alignment, alignment_width));
            break_above(shaped.layout_mut(), width, above, aligned);
            #[cfg(any(test, feature = "testing"))]
            {
                self.rebroken += 1;
            }
        }
        let line_height = paragraph.line_height.unwrap_or(paragraph.font_size * 1.2);
        let cuts = cutting.as_ref().map_or(&[][..], |cutting| &cutting.lines);
        let mut lines = KeptLines::of(shaped.laid_out(), kept.count, cuts, kept.reach, line_height);
        if justified {
            lines = lines.justified(shaped.laid_out(), cuts);
        }
        let layout = shaped.laid_out();
        lines = lines.at_the_foot_of_the_text(layout, cuts, || match &cutting {
            Some(cutting) => cutting.boxes.clone(),
            None => LineBoxes::of(paragraph, layout, &shaped.spans),
        });
        // Its lines may be others than the ones the box was found of.
        shaped.ink = OnceLock::new();
        shaped.has_broken |= shaped.laid_out().len() > 1;
        let mut layout = ParagraphLayout {
            shaping,
            lent: None,
            lines,
            alignment_width,
            alignment,
            max_lines: line_limit(paragraph.max_lines),
            wrap: paragraph.wrap,
            cutting,
            dropped: kept.dropped,
            stands_as_lent: false,
            kept_text: kept.text,
            placed: OnceLock::new(),
            stable_widths: kept.stable_widths,
            counted: None,
            read: AtomicBool::new(false),
        };
        validate_lines(&layout)?;
        if shaped_anew || has_new_boxes {
            validate_items(&layout)?;
        }
        let shaped = Arc::make_mut(&mut layout.shaping);
        shaped.has_broken |= was_counted;
        let stands = is_own && purpose == Purpose::Commit && shaped.room == 0 && !shaped.has_broken;
        let label = stands
            .then(|| Label::of(paragraph, shaped.laid_out(), &shaped.text))
            .flatten();
        let spare = match label {
            Some(label) => shaped.hold(label),
            None if shaped_anew && shaped.room == 0 => shaped.fit(),
            None => {
                shaped.lines_moved(parted);
                None
            }
        };
        // One long text's buffers do not stay held.
        if shaped_anew && spare.is_some() && shaped.text.len() <= SPARE_SPAN_TEXT {
            self.working_layout = spare;
        }
        Ok(layout)
    }

    /// The ellipsis that cuts `paragraph` and how wide it is: a paragraph of its own, in the
    /// paragraph's own style, which every text of that style shares through the shape cache.
    fn ellipsis(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
    ) -> Result<(Arc<Shaping>, f32), TextLayoutError> {
        let ellipsis = self.shape(&ParagraphSpec {
            spans: &[(ELLIPSIS.to_owned(), None)],
            inline_boxes: &[],
            max_width: None,
            min_width: 0.0,
            max_height: None,
            text_align: TextAlign::Left,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: false,
            overflow: TextOverflow::Visible,
            ..*paragraph
        })?;
        let width = ellipsis.reach();
        Ok((Arc::clone(&ellipsis.shaping), width))
    }

    /// Shapes `paragraph`'s spans. Lines that an ellipsis cuts, or that end at hard breaks
    /// alone, are left as long as the text makes them.
    ///
    /// A run painted with synthetic bold (painting ARCHITECTURE, mapping
    /// decision 10) advances each cluster by the width its outline grows, so
    /// emboldened glyphs keep the face's side bearings instead of crowding:
    /// the spans are shaped again with that width added to their letter
    /// spacing over each such run. Text no style asks to be SemiBold or
    /// heavier is shaped once.
    ///
    /// They are shaped into the buffers of `room` where nothing else holds them and they serve
    /// this text ([`Shaping::serves`]), and otherwise into the context's own, which
    /// [`lay_out`](Self::lay_out) takes back. A label has no buffers: the text that takes its place
    /// is one again out of the context's, but for one a measurement shapes, which gets buffers of its
    /// own and stays in them.
    fn shape_spans(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        room: Option<Arc<Shaping>>,
        purpose: Purpose,
    ) -> Result<Arc<Shaping>, TextLayoutError> {
        #[cfg(any(test, feature = "testing"))]
        {
            self.shaped += 1;
        }
        // Nothing else holds it, so there is nothing to copy.
        let mut own = room
            .filter(|room| Arc::strong_count(room) == 1)
            .filter(|room| room.is_label() || room.serves(paragraph.spans));
        if let Some(own) = &mut own {
            let own = Arc::make_mut(own);
            // A changed text that is measured is laid out next, out of what that keeps of it.
            let grows_its_own = purpose == Purpose::Measure && own.serves(paragraph.spans);
            if !own.is_label() || grows_its_own {
                own.remember_room();
            }
        }
        let mut shaping = own.unwrap_or_else(|| {
            let layout = self.working_layout.take().unwrap_or_default();
            Arc::new(Shaping::over(layout))
        });
        let shaped = Arc::make_mut(&mut shaping);
        if shaped.is_label() && shaped.room == 0 {
            shaped.shape_in(self.working_layout.take().unwrap_or_default());
        }
        self.shape_spans_spaced(paragraph, &[], shaped)?;
        let advances = bold_advances(
            shaped.laid_out(),
            paragraph.spans,
            paragraph.default_style,
            paragraph.font_weight_adjustment,
        );
        if !advances.is_empty() {
            self.shape_spans_spaced(paragraph, &advances, shaped)?;
        }
        Ok(shaping)
    }

    /// [`Self::shape_spans`] with each of `advances` set over its byte range, into `into`.
    fn shape_spans_spaced(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        advances: &[BoldAdvance],
        into: &mut Shaping,
    ) -> Result<(), TextLayoutError> {
        let spans = paragraph.spans;
        let text = self.joined_text(spans);
        let breaks = one_break_per_crlf(&text);

        // Families are resolved against the collection before the builder
        // borrows it (`resolve_families`).
        // The properties go into the context's scratch, so a shaping allocates
        // for them only past what an earlier one grew it to.
        let mut style_scratch = std::mem::take(&mut self.style_scratch);
        let mut span_scratch = std::mem::take(&mut self.span_scratch);
        for style in paragraph
            .default_style
            .into_iter()
            .chain(spans.iter().filter_map(|(_, style)| style.as_ref()))
        {
            let listed = style.font_family_fallback().iter();
            for name in style.font_family().into_iter().chain(listed) {
                let name = &**name;
                self.fonts.report_missing_icon_face(name, || {
                    holds_exactly(&mut self.font_ctx.collection, name)
                });
            }
        }
        let collection = &mut self.font_ctx.collection;
        let default_family = family(collection, None);
        let default_family_name = ShapedFamily::of(collection, paragraph.default_style);
        if let Some(style) = paragraph.default_style {
            properties(
                collection,
                style,
                None,
                paragraph.font_weight_adjustment,
                &mut style_scratch,
            );
        }
        let defaults_end = style_scratch.len();
        let default_span = shaped_span(
            0,
            default_family_name,
            paragraph.default_style,
            None,
            paragraph.font_weight_adjustment,
        );
        let mut start = 0;
        into.spans.clear();
        into.spans.reserve_exact(spans.len());
        for (span, style) in spans {
            let range = start..start + span.len();
            start = range.end;
            if let Some(style) = style {
                properties(
                    collection,
                    style,
                    paragraph.default_style,
                    paragraph.font_weight_adjustment,
                    &mut style_scratch,
                );
            }
            let shaped = match style {
                Some(style) => {
                    let name = ShapedFamily::of(collection, Some(style));
                    shaped_span(
                        span.len(),
                        name,
                        Some(style),
                        paragraph.default_style,
                        paragraph.font_weight_adjustment,
                    )
                }
                None => ShapedSpan {
                    len: span.len(),
                    ..default_span.clone()
                },
            };
            into.spans.push(shaped);
            span_scratch.push((range, style_scratch.len()));
        }

        // Unquantized: the layout is in logical pixels, and Parley's
        // quantization would round ascent, descent and the leading halves to
        // whole logical pixels, which at a device scale other than 1 is not
        // the device grid. Metrics stay exact, and a baseline reaches the
        // device grid once, when it is placed (`(baseline * scale).round()`);
        // `tests/parley_metrics_oracle.rs` pins the agreement.
        let mut builder = self
            .layout_ctx
            .ranged_builder(&mut self.font_ctx, &breaks, 1.0, false);
        // The explicit direction is the paragraph's bidi base direction, as
        // SkParagraph's `TextDirection` is: Latin-first text under `Rtl` is
        // ordered as a right-to-left paragraph (mapping decision 12).
        builder.set_base_direction(match paragraph.direction {
            TextDirection::Ltr => BaseDirection::Ltr,
            TextDirection::Rtl => BaseDirection::Rtl,
        });
        // Flutter sizes a line by its runs alone; Parley starts every line with
        // the root span's box (CSS's strut, CSS 2 §10.8), so a root font no span
        // uses would make every line taller. The root therefore takes the first
        // text's box-shaping properties, whose box that text makes anyway, and
        // the root's own values of them are pushed back over the text after it,
        // so no later span inherits the first span's from the root. A paragraph
        // of one span pushes nothing more.
        let first_text = spans.iter().position(|(text, _)| !text.is_empty());
        let span_properties = |index: usize| {
            let begin = index
                .checked_sub(1)
                .map_or(defaults_end, |previous| span_scratch[previous].1);
            begin..span_scratch[index].1
        };
        let mut strut =
            first_text.map_or_default(|index| Strut::of(&style_scratch[span_properties(index)]));
        let tail = first_text.map_or(text.len(), |index| span_scratch[index].0.end)..text.len();
        let mut properties = style_scratch.drain(..);
        {
            let mut push_root =
                |property: StyleProperty<'static, Unpainted>| match strut.takes(&property) {
                    true if !tail.is_empty() => builder.push(property, tail.clone()),
                    true => {}
                    false => builder.push_default(property),
                };
            push_root(default_family);
            push_root(StyleProperty::FontSize(paragraph.font_size));
            if let Some(weight) = adjusted_weight(
                paragraph.default_style,
                None,
                paragraph.font_weight_adjustment,
            ) {
                push_root(StyleProperty::FontWeight(FontWeight::new(weight)));
            }
            // A word wider than the line breaks between its glyphs instead of
            // overflowing the line. `BreakWord` rather than `Anywhere`: the
            // min-content width stays the widest word (flui-painting
            // `ARCHITECTURE.md`, mapping decision 15).
            push_root(StyleProperty::OverflowWrap(OverflowWrap::BreakWord));
            // No explicit height is 1.2 em of each run's own size, so a larger
            // span grows its line box; an explicit height is one absolute line
            // box for the paragraph.
            push_root(StyleProperty::LineHeight(match paragraph.line_height {
                Some(height) => LineHeight::Absolute(height),
                None => LineHeight::FontSizeRelative(1.2),
            }));
            for property in properties.by_ref().take(defaults_end) {
                push_root(property);
            }
        }
        if !tail.is_empty() {
            for property in strut.unset_by_root() {
                builder.push(property, tail.clone());
            }
        }
        let mut taken = defaults_end;
        for (index, (range, end)) in span_scratch.drain(..).enumerate() {
            for property in properties.by_ref().take(end - taken) {
                if Some(index) == first_text && Strut::shapes_the_box(&property) {
                    builder.push_default(property);
                } else {
                    builder.push(property, range.clone());
                }
            }
            taken = end;
        }
        for advance in advances {
            builder.push(
                StyleProperty::LetterSpacing(advance.letter_spacing),
                advance.range.clone(),
            );
            if let Some(features) = &advance.features {
                builder.push(
                    StyleProperty::FontFeatures(FontFeatures::List(Cow::Borrowed(features))),
                    advance.range.clone(),
                );
            }
        }
        drop(properties);
        self.style_scratch = style_scratch;
        self.span_scratch = span_scratch;
        inline_box::push(&mut builder, paragraph.inline_boxes, &text);
        // It clears what the layout held, and allocates only past its capacity.
        builder.build_into(into.layout_mut(), &breaks);
        // Reject overflow before the line breaker consumes derived advances.
        let widths = into.layout_mut().calculate_content_widths();
        if !widths.min.is_finite() || !widths.max.is_finite() {
            return Err(TextLayoutError::NonFiniteGeometry);
        }
        into.layout_mut().break_all_lines(paragraph.shaped_width());
        into.forget();
        into.text = text;
        into.content_widths = (widths.min, widths.max);
        into.set_closer = sets_closer(paragraph);
        into.one_line_box = set_one_line_box(paragraph);
        Ok(())
    }
}

/// The advance a run painted with synthetic bold adds to each of its
/// clusters over one span's share of it, set as that span's letter spacing.
struct BoldAdvance {
    /// The span's bytes inside the run.
    range: std::ops::Range<usize>,
    /// The span's own letter spacing (or the paragraph's default style's)
    /// plus the width the bold grows an outline by at the run's size, in
    /// logical pixels.
    letter_spacing: f32,
    /// The span's font features with the optional ligatures switched back
    /// on, when the span sets no letter spacing of its own. Parley switches
    /// `liga`, `clig`, `dlig` and `hlig` off under any letter spacing, as
    /// CSS asks for authored spacing; the bold's advance is not authored, so
    /// `liga` and `clig` keep their default and the span's own features
    /// still win. `None` keeps Parley's choice for authored spacing.
    features: Option<Vec<FontFeature>>,
}

/// The advance synthetic bold adds to each span's share of each run of
/// `layout`. Empty, with no allocation, when no span asks for SemiBold or
/// heavier on a face that lacks it.
///
/// The weight is each span's own, not the run's: fontique gives SemiBold and
/// Regular on a Regular face one font instance, so Parley shapes them as one
/// run whose attributes are its first span's. The spans' different letter
/// spacing splits that run on the second pass, so paint reads each span's
/// weight from a run of its own.
fn bold_advances(
    layout: &Layout<Unpainted>,
    spans: &[(String, Option<TextStyle>)],
    default: Option<&TextStyle>,
    adjustment: i32,
) -> Vec<BoldAdvance> {
    const LIGATURES_ON: [FontFeature; 2] = [
        FontFeature::new(Tag::new(b"liga"), 1),
        FontFeature::new(Tag::new(b"clig"), 1),
    ];
    let mut advances = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let run_range = run.text_range();
            let mut traits = None;
            let mut start = 0;
            for (text, style) in spans {
                let span = start..start + text.len();
                start = span.end;
                let range = span.start.max(run_range.start)..span.end.min(run_range.end);
                if range.is_empty() {
                    continue;
                }
                let style = style.as_ref();
                let requested = span_weight(style, default, adjustment);
                if requested.is_nan() || requested < crate::glyphs::Synthesis::BOLD_THRESHOLD {
                    continue;
                }
                let traits = *traits.get_or_insert_with(|| display::FaceTraits::of(run.font()));
                let synthesis = display::synthesis_of(&run.synthesis(), requested, &traits);
                let grown = synthesis.embolden_width(run.font_size());
                if grown.is_nan() || grown <= 0.0 {
                    continue;
                }
                let authored = style
                    .and_then(TextStyle::letter_spacing)
                    .or_else(|| default.and_then(TextStyle::letter_spacing));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Parley's letter spacing is f32, as the span's own is pushed"
                )]
                let own = authored.unwrap_or(0.0) as f32;
                // Parley's own test for spacing that switches the ligatures off.
                let features = (own.abs() < f32::EPSILON).then(|| {
                    let own_features = style
                        .filter(|style| !style.font_features().is_empty())
                        .or(default)
                        .map_or_default(font_features);
                    LIGATURES_ON.into_iter().chain(own_features).collect()
                });
                advances.push(BoldAdvance {
                    range,
                    letter_spacing: own + grown,
                    features,
                });
            }
        }
    }
    advances
}

/// The weight a span is shaped at: its own or the paragraph default's,
/// moved by the bold-text adjustment, as the span's properties push it;
/// Regular (400) when neither sets one.
fn span_weight(style: Option<&TextStyle>, default: Option<&TextStyle>, adjustment: i32) -> f32 {
    adjusted_weight(style, default, adjustment).unwrap_or_else(|| {
        style
            .and_then(TextStyle::font_weight)
            .or_else(|| default.and_then(TextStyle::font_weight))
            .map_or(400.0, |weight| f32::from(weight.value()))
    })
}

/// `text` as Parley is handed it: a CR directly before an LF becomes a
/// space, so CR LF breaks the line once, as a lone LF does, where Parley
/// breaks at the CR and again at the LF. The space is the CR's one byte, so
/// every byte offset into the layout (clusters, span lengths) still indexes
/// `text`; as trailing whitespace it adds nothing to the
/// line's width.
fn one_break_per_crlf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", " \n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// What a span of `len` bytes styled `style` in `family` was shaped with.
fn shaped_span(
    len: usize,
    family: ShapedFamily,
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
    adjustment: i32,
) -> ShapedSpan {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a style's f64 size narrows to the f32 it is shaped at"
    )]
    ShapedSpan {
        len,
        family,
        weight: adjusted_weight(style, default, adjustment).unwrap_or_else(|| {
            style
                .and_then(TextStyle::font_weight)
                .map_or(400.0, |weight| f32::from(weight.value()))
        }),
        italic: style
            .and_then(TextStyle::font_style)
            .is_some_and(|font_style| font_style == FontStyle::Italic),
        size: style.and_then(TextStyle::font_size).map(|size| size as f32),
    }
}

/// The families text styled `style`, merged over its ancestors, is shaped with, in order
/// (`resolve_families`).
fn families_of<'a, 'c>(
    collection: &'c mut Collection,
    style: Option<&'a TextStyle>,
) -> impl Iterator<Item = Family<'a>> + use<'a, 'c> {
    let requested = style.and_then(TextStyle::font_family);
    let fallback = style.map(|style| style.font_family_fallback().as_slice());
    resolve_families(requested, fallback.unwrap_or_default(), |name| {
        holds_exactly(collection, name)
    })
}

/// The families of [`families_of`] as Parley takes them: each cluster is set in the first that maps
/// it, so a listed family supplies the glyphs those before it lack, and only then in one of the
/// collection's fallback order, which a collection fed from the host takes from FLUI's lists for it
/// (`FontCollection::with_host_fonts`).
///
/// A family that adds no face is left out: a name given twice, or a generic bound to families
/// the list has.
fn family(
    collection: &mut Collection,
    style: Option<&TextStyle>,
) -> StyleProperty<'static, Unpainted> {
    let families: SmallVec<[Family<'_>; 4]> = families_of(collection, style).collect();
    let mut faces: SmallVec<[FamilyId; 4]> = SmallVec::new();
    let mut names: SmallVec<[FontFamilyName<'static>; 1]> = SmallVec::new();
    for family in families {
        let held = faces.len();
        let name = match family {
            Family::Name(name) => {
                if let Some(id) = collection.family_id(name)
                    && !faces.contains(&id)
                {
                    faces.push(id);
                }
                FontFamilyName::Named(Cow::Owned(name.as_str().to_owned()))
            }
            generic => {
                let generic = match generic {
                    Family::Serif => GenericFamily::Serif,
                    Family::Cursive => GenericFamily::Cursive,
                    Family::Fantasy => GenericFamily::Fantasy,
                    Family::Monospace => GenericFamily::Monospace,
                    Family::SansSerif | Family::Name(_) => GenericFamily::SansSerif,
                };
                for id in collection.generic_families(generic) {
                    if !faces.contains(&id) {
                        faces.push(id);
                    }
                }
                FontFamilyName::Generic(generic)
            }
        };
        if faces.len() > held || names.is_empty() {
            names.push(name);
        }
    }
    StyleProperty::FontFamily(match names.into_inner() {
        Ok([only]) => FontFamily::Single(only),
        Err(names) => FontFamily::List(Cow::Owned(names.into_vec())),
    })
}

impl ShapedFamily {
    /// The first family text styled `style` is shaped with ([`families_of`]).
    fn of(collection: &mut Collection, style: Option<&TextStyle>) -> Self {
        let first = families_of(collection, style).next();
        Self::Generic(match first.unwrap_or(Family::SansSerif) {
            Family::Name(name) => return Self::Named(name.clone()),
            Family::Serif => Generic::Serif,
            Family::SansSerif => Generic::SansSerif,
            Family::Cursive => Generic::Cursive,
            Family::Fantasy => Generic::Fantasy,
            Family::Monospace => Generic::Monospace,
        })
    }
}

/// Whether `collection` holds a family spelled exactly `name`.
///
/// fontique looks family names up without regard to case; the rule asks for
/// the exact spelling, as fontdb matches names, so a
/// style naming `"segoe ui"` degrades to the sans-serif generic rather than
/// shaping in Segoe UI on one host and in the generic's family on another.
pub(crate) fn holds_exactly(collection: &mut Collection, name: &str) -> bool {
    collection
        .family_id(name)
        .and_then(|id| collection.family_name(id))
        .is_some_and(|held| held == name)
}

/// One resolved request for both family matching and the variable weight axis.
/// Zero deliberately keeps the existing authored matching/axis behavior.
#[expect(
    clippy::cast_possible_truncation,
    reason = "valid axes use shaping f32; the adjusted result is bounded to 1..1000"
)]
fn adjusted_weight(
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
    adjustment: i32,
) -> Option<f32> {
    if adjustment == 0 {
        return None;
    }
    let variations = style
        .filter(|style| {
            style
                .font_variations()
                .iter()
                .any(|variation| (variation.value as f32).is_finite())
        })
        .or(default);
    let axis = variations.and_then(|style| {
        style.font_variations().iter().rev().find_map(|variation| {
            let value = variation.value as f32;
            (variation.axis == OpenTypeTag::WEIGHT && value.is_finite()).then_some(f64::from(value))
        })
    });
    let authored = axis.unwrap_or_else(|| {
        style
            .and_then(TextStyle::font_weight)
            .or_else(|| default.and_then(TextStyle::font_weight))
            .map_or(400.0, |weight| f64::from(weight.value()))
    });
    Some((authored + f64::from(adjustment)).clamp(1.0, 1000.0) as f32)
}

/// Which box-shaping properties a paragraph's root takes from its first text, so that its line
/// boxes are Flutter's (see where the root is pushed in `shape`).
///
/// A set of property kinds: `first` holds the kinds the first text sets, `root` the kinds the
/// root's own properties supplied for them. Nothing is allocated.
#[derive(Default)]
struct Strut {
    first: u8,
    root: u8,
}

impl Strut {
    const FAMILY: u8 = 1;
    const SIZE: u8 = 1 << 1;
    const WEIGHT: u8 = 1 << 2;
    const STYLE: u8 = 1 << 3;
    const WIDTH: u8 = 1 << 4;
    const VARIATIONS: u8 = 1 << 5;
    const LINE_HEIGHT: u8 = 1 << 6;

    /// The kind of a property that sizes a run's box, or `None`.
    fn kind(property: &StyleProperty<'_, Unpainted>) -> Option<u8> {
        Some(match property {
            StyleProperty::FontFamily(_) => Self::FAMILY,
            StyleProperty::FontSize(_) => Self::SIZE,
            StyleProperty::FontWeight(_) => Self::WEIGHT,
            StyleProperty::FontStyle(_) => Self::STYLE,
            StyleProperty::FontWidth(_) => Self::WIDTH,
            StyleProperty::FontVariations(_) => Self::VARIATIONS,
            StyleProperty::LineHeight(_) => Self::LINE_HEIGHT,
            _ => return None,
        })
    }

    fn shapes_the_box(property: &StyleProperty<'_, Unpainted>) -> bool {
        Self::kind(property).is_some()
    }

    fn of(first_text: &[StyleProperty<'static, Unpainted>]) -> Self {
        Self {
            first: first_text
                .iter()
                .filter_map(Self::kind)
                .fold(0, |kinds, kind| kinds | kind),
            root: 0,
        }
    }

    /// Whether the first text's value replaces this root property at the root, in which case
    /// the root's value goes over the text after the first.
    fn takes(&mut self, property: &StyleProperty<'_, Unpainted>) -> bool {
        match Self::kind(property) {
            Some(kind) if self.first & kind != 0 => {
                self.root |= kind;
                true
            }
            _ => false,
        }
    }

    /// Parley's defaults for the kinds the first text sets and the root does not, which the
    /// text after the first gets back. The root always holds a family, a size and a line height.
    fn unset_by_root(&self) -> impl Iterator<Item = StyleProperty<'static, Unpainted>> {
        let unset = self.first & !self.root;
        [
            (Self::WEIGHT, StyleProperty::FontWeight(FontWeight::NORMAL)),
            (
                Self::STYLE,
                StyleProperty::FontStyle(ParleyFontStyle::Normal),
            ),
            (
                Self::WIDTH,
                StyleProperty::FontWidth(parley::FontWidth::NORMAL),
            ),
            (
                Self::VARIATIONS,
                StyleProperty::FontVariations(FontVariations::List(Cow::Borrowed(&[]))),
            ),
        ]
        .into_iter()
        .filter_map(move |(kind, property)| (unset & kind != 0).then_some(property))
    }
}

/// Pushes the Parley properties `style` sets onto `properties`, with a resolved
/// weight adjustment.
#[expect(
    clippy::cast_possible_truncation,
    reason = "f64 style values narrow to Parley's f32 layout space"
)]
fn properties(
    collection: &mut Collection,
    style: &TextStyle,
    default: Option<&TextStyle>,
    adjustment: i32,
    properties: &mut Vec<StyleProperty<'static, Unpainted>>,
) {
    let adjusted = adjusted_weight(Some(style), default, adjustment);
    if style.font_family().is_some() || !style.font_family_fallback().is_empty() {
        properties.push(family(collection, Some(style)));
    }
    if let Some(weight) = adjusted {
        properties.push(StyleProperty::FontWeight(FontWeight::new(weight)));
    } else if let Some(weight) = style.font_weight() {
        properties.push(StyleProperty::FontWeight(FontWeight::new(f32::from(
            weight.value(),
        ))));
    }
    if let Some(font_style) = style.font_style() {
        properties.push(StyleProperty::FontStyle(match font_style {
            FontStyle::Normal => ParleyFontStyle::Normal,
            FontStyle::Italic => ParleyFontStyle::Italic,
        }));
    }
    if let Some(size) = style.font_size() {
        properties.push(StyleProperty::FontSize(size as f32));
    }
    if let Some(spacing) = style.letter_spacing() {
        properties.push(StyleProperty::LetterSpacing(spacing as f32));
    }
    if let Some(spacing) = style.word_spacing() {
        properties.push(StyleProperty::WordSpacing(spacing as f32));
    }
    let features = font_features(style);
    if !features.is_empty() {
        properties.push(StyleProperty::FontFeatures(FontFeatures::List(Cow::Owned(
            features,
        ))));
    }
    let variations: Vec<_> = style
        .font_variations()
        .iter()
        .filter_map(|variation| {
            let value = variation.value as f32;
            let value = if variation.axis == OpenTypeTag::WEIGHT && value.is_finite() {
                adjusted.unwrap_or(value)
            } else {
                value
            };
            value.is_finite().then_some(FontVariation::new(
                Tag::from_bytes(variation.axis.to_bytes()),
                value,
            ))
        })
        .collect();
    if !variations.is_empty() {
        properties.push(StyleProperty::FontVariations(FontVariations::List(
            Cow::Owned(variations),
        )));
    }
    if let Some(height) = style.height() {
        properties.push(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            height as f32,
        )));
    }
}

/// The OpenType features `style` sets, as Parley takes them.
fn font_features(style: &TextStyle) -> Vec<FontFeature> {
    style
        .font_features()
        .iter()
        .map(|feature| FontFeature::new(Tag::from_bytes(feature.tag.to_bytes()), feature.value))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::typography::{TextOverflow, TextStyle};
    use flui_foundation::TextDirection;

    use super::{ParagraphLayout, ParagraphSpec};
    use crate::text_layout::{FontCollection, TextContext};

    const WIDTH: f32 = 400.0;

    fn shaped(text: &str, direction: TextDirection) -> ParagraphLayout {
        let spans: Vec<(String, Option<TextStyle>)> = vec![(text.to_owned(), None)];
        TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: Some(WIDTH),
                min_width: WIDTH,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction,
                max_lines: None,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("valid fixture shapes")
    }

    fn first_line_offset(paragraph: &ParagraphLayout) -> f32 {
        paragraph
            .shaping
            .laid_out()
            .get(0)
            .expect("BUG: non-empty text lays out at least one line")
            .metrics()
            .offset
    }

    /// The explicit direction is the paragraph's bidi base direction, as
    /// SkParagraph's is: a Latin-first paragraph under `Rtl` is a
    /// right-to-left paragraph whose lines start at the right edge, and a
    /// Hebrew-first one under `Ltr` stays left-to-right (`ARCHITECTURE.md`,
    /// mapping decision 12).
    #[test]
    fn the_direction_sets_the_base_direction_and_the_line_start() {
        let ltr = shaped("abc 123 !", TextDirection::Ltr);
        let rtl = shaped("abc 123 !", TextDirection::Rtl);

        assert!(
            first_line_offset(&ltr).abs() < f32::EPSILON,
            "an Ltr line starts at the left edge, got {}",
            first_line_offset(&ltr)
        );
        assert!(
            first_line_offset(&rtl) > 0.0,
            "an Rtl line is pushed toward the right edge, got {}",
            first_line_offset(&rtl)
        );
        assert!(
            !ltr.shaping.is_rtl(),
            "Latin-first text under Ltr is a left-to-right paragraph"
        );
        assert!(
            rtl.shaping.is_rtl(),
            "Latin-first text under Rtl is a right-to-left paragraph"
        );
        assert!(
            !shaped("\u{05E9}\u{05DC}\u{05D5}\u{05DD} abc", TextDirection::Ltr)
                .shaping
                .is_rtl(),
            "Hebrew-first text under Ltr is a left-to-right paragraph"
        );
    }

    /// On a collection holding the bundled Roboto and an icon face, a glyph the
    /// style's family lacks measures in Roboto, the collection's last fallback,
    /// not as `.notdef`: Cyrillic in Material Icons measures exactly as Cyrillic
    /// in Roboto.
    #[test]
    fn a_glyph_the_named_family_lacks_measures_in_roboto_on_the_bundled_collection() {
        // The icon face is registered here: a collection holds one only where a
        // package asked for it, and a family the collection lacks would reach
        // Roboto as a generic, not through the fallback this test is about.
        const MATERIAL_ICONS: &[u8] =
            include_bytes!("../../assets/fonts/MaterialIcons-Regular.ttf");
        let fonts = FontCollection::new();
        fonts
            .register_font(MATERIAL_ICONS)
            .expect("the icon face loads");
        assert!(fonts.holds("Material Icons"), "the icon family is held");
        let width = |family: &str| {
            let style = TextStyle::new().with_font_family(family);
            let spans: Vec<(String, Option<TextStyle>)> = vec![("Привет".to_owned(), Some(style))];
            TextContext::new(&fonts)
                .shape(&ParagraphSpec {
                    font_weight_adjustment: 0,
                    spans: &spans,
                    inline_boxes: &[],
                    default_style: None,
                    font_size: 16.0,
                    max_width: None,
                    min_width: 0.0,
                    text_align: crate::typography::TextAlign::Start,
                    line_height: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    wrap: true,
                    overflow: TextOverflow::Visible,
                    max_height: None,
                })
                .expect("valid fixture shapes")
                .metrics()
                .width
        };
        let roboto = width("Roboto");
        let icons = width("Material Icons");
        assert!(
            (icons - roboto).abs() < 1e-3,
            "Cyrillic in Material Icons measures {icons}, in Roboto {roboto}"
        );
    }

    fn wrapped(max_lines: Option<usize>) -> ParagraphLayout {
        let spans: Vec<(String, Option<TextStyle>)> = vec![(
            "one two three four five six seven eight nine ten".to_owned(),
            None,
        )];
        TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: Some(60.0),
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: Some(20.0),
                direction: TextDirection::Ltr,
                max_lines,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("valid fixture shapes")
    }

    /// `max_lines` stops the metrics at the kept lines: the height covers
    /// only them and `truncated` says lines were dropped. Without it the
    /// same paragraph reports every line.
    #[test]
    fn max_lines_truncates_parley_metrics() {
        let full = wrapped(None).metrics();
        assert!(
            full.line_count > 2,
            "the probe must wrap past two lines, got {}",
            full.line_count
        );
        assert!(!full.truncated);

        let kept = wrapped(Some(2)).metrics();
        assert_eq!(kept.line_count, 2);
        assert!(kept.truncated, "dropping lines reports truncation");
        assert!(
            (kept.height - 40.0).abs() < 1e-3,
            "two 20 px lines, got {}",
            kept.height
        );
        assert!(kept.height < full.height);
        assert!(kept.width <= 60.0 + 1e-3);

        let exact = wrapped(Some(full.line_count)).metrics();
        assert!(!exact.truncated, "keeping every line is no truncation");
        assert!((exact.height - full.height).abs() < 1e-3);
    }

    /// The empty line after the last break leaves with its height alone, and
    /// comes back as it was: justified lines stay as wide as they are set. Only
    /// the first of two equal answers changes the paragraph.
    #[test]
    fn the_last_line_is_left_out_and_taken_back() {
        let spans = [("one two three four five six\n".to_owned(), None)];
        let mut paragraph = TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: Some(96.0),
                min_width: 96.0,
                text_align: crate::typography::TextAlign::Justify,
                line_height: Some(20.0),
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("the fixture shapes");
        let whole = paragraph.metrics();
        assert!(
            whole.max_line_width > f64::from(paragraph.reach()),
            "a line is set wider than its text"
        );

        assert!(paragraph.leave_last_line_out(true));
        assert!(!paragraph.leave_last_line_out(true));
        let left = paragraph.metrics();
        assert_eq!(left.line_count + 1, whole.line_count);
        assert!((left.height + 20.0 - whole.height).abs() < 1e-3);
        assert!((left.max_line_width - whole.max_line_width).abs() < f64::EPSILON);

        assert!(paragraph.leave_last_line_out(false));
        assert!(!paragraph.leave_last_line_out(false));
        assert_eq!(format!("{:?}", paragraph.metrics()), format!("{whole:?}"));
    }

    /// The content widths are the widest word and the single-line width,
    /// whatever width the paragraph was broken at.
    #[test]
    fn content_widths_bound_every_break_width() {
        let paragraph = wrapped(None);
        let (min, max) = paragraph.content_widths();
        assert!(min > 0.0 && min < max, "min {min}, max {max}");
        let spans: Vec<(String, Option<TextStyle>)> = vec![("seven".to_owned(), None)];
        let seven = TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .metrics()
            .width;
        assert!(
            min >= seven - 1e-3,
            "min {min} covers the word 'seven' ({seven})"
        );
    }

    /// A font's own decoration metrics are used where they are in range; the
    /// values past an em, which a broken font reports, and non-finite ones
    /// fall back to an eighteenth of an em.
    #[test]
    fn decoration_metrics_trust_the_font_only_in_range() {
        use parley::FontMetrics;

        use super::{DecorationMetrics, LinePlacement};

        let size = 72.0;
        let em_18 = 4.0;
        let font = FontMetrics {
            ascent: 66.0,
            x_height: Some(38.0),
            underline_offset: -7.0,
            underline_size: 3.0,
            strikethrough_offset: 20.0,
            strikethrough_size: 5.0,
            descent: 18.0,
            leading: 0.0,
            cap_height: None,
        };
        assert_eq!(
            DecorationMetrics::of(&font, size),
            DecorationMetrics {
                underline: LinePlacement {
                    top: 7.0,
                    thickness: 3.0
                },
                overline: LinePlacement {
                    top: -66.0,
                    thickness: 3.0
                },
                line_through: LinePlacement {
                    top: -20.0,
                    thickness: 5.0
                },
            },
            "a font's metrics in range are its own"
        );

        // 2048 units per em over 18, unscaled: past an em at 72 px.
        let units = 2048.0 / 18.0;
        let out_of_range = FontMetrics {
            underline_offset: units,
            underline_size: units,
            strikethrough_offset: units,
            strikethrough_size: units,
            ..font
        };
        let not_finite = FontMetrics {
            ascent: f32::NAN,
            x_height: Some(f32::INFINITY),
            underline_offset: f32::NAN,
            underline_size: f32::INFINITY,
            strikethrough_offset: f32::NEG_INFINITY,
            strikethrough_size: f32::NAN,
            ..font
        };
        for (fixture, metrics, ascent, x_height) in [
            ("out of range", out_of_range, 66.0, 38.0),
            ("not finite", not_finite, 72.0 * 0.8, 72.0 * 0.5),
        ] {
            assert_eq!(
                DecorationMetrics::of(&metrics, size),
                DecorationMetrics {
                    underline: LinePlacement {
                        top: em_18,
                        thickness: em_18
                    },
                    overline: LinePlacement {
                        top: -ascent,
                        thickness: em_18
                    },
                    line_through: LinePlacement {
                        top: -(x_height / 2.0) - em_18 / 2.0,
                        thickness: em_18
                    },
                },
                "{fixture} metrics fall back"
            );
        }
    }
}

#[cfg(test)]
mod relayout_tests {
    use std::sync::Arc;

    use crate::typography::{TextAlign, TextOverflow, TextStyle};
    use flui_foundation::TextDirection;

    use parley::Layout;

    use super::{Dropped, ParagraphLayout, ParagraphSpec, Unpainted};
    use crate::text_layout::{FontCollection, TextContext};

    type Spans = Vec<(String, Option<TextStyle>)>;

    fn spans(texts: &[&str]) -> Spans {
        texts
            .iter()
            .map(|text| ((*text).to_owned(), None))
            .collect()
    }

    fn spec(spans: &Spans, max_width: f32) -> ParagraphSpec<'_> {
        ParagraphSpec {
            font_weight_adjustment: 0,
            spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: Some(max_width),
            min_width: 0.0,
            text_align: TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: true,
            overflow: TextOverflow::Visible,
            max_height: None,
        }
    }

    /// What a layout lays out: its text and its metrics.
    fn laid_out(layout: &ParagraphLayout) -> (String, String) {
        (
            layout.shaping.text.to_string(),
            format!("{:?}", layout.metrics()),
        )
    }

    fn fresh(fonts: &FontCollection, paragraph: &ParagraphSpec<'_>) -> (String, String) {
        laid_out(
            &TextContext::new(fonts)
                .shape(paragraph)
                .expect("the fixture shapes"),
        )
    }

    /// A space the font kerns is narrower between two words than at the end of a line,
    /// where it is shaped on its own. Set close enough, it moves the pen back in the
    /// one place alone, so the answer of one breaking does not stand for the next.
    #[test]
    fn letters_set_closer_are_asked_at_each_breaking() {
        const TEXT: &str = "HHH THH";
        let fonts = FontCollection::new();
        let mut ctx = TextContext::new(&fonts);
        let mut shaped = |letter_spacing: f64, max_width: f32| {
            let style = TextStyle::new().with_letter_spacing(letter_spacing);
            let spans: Spans = vec![(TEXT.to_owned(), Some(style))];
            let paragraph = spec(&spans, max_width);
            let mut shaped = ctx
                .shape_spans(&paragraph, None, super::Purpose::Measure)
                .expect("the fixture shapes");
            let shaped = Arc::get_mut(&mut shaped).expect("nothing else holds it");
            let steps_back = shaped.steps_back();
            shaped.layout_mut().break_all_lines(None);
            (steps_back, shaped.steps_back(), shaped.laid_out().clone())
        };
        let space = |layout: &Layout<Unpainted>| {
            layout
                .lines()
                .flat_map(|line| line.runs())
                .flat_map(|run| run.clusters())
                .find(|cluster| cluster.text_range() == (3..4))
                .expect("the text holds a space")
                .advance()
        };
        let (_, _, mut layout) = shaped(0.0, 400.0);
        let between = space(&layout);
        layout.break_all_lines(Some(40.0));
        let at_the_end = space(&layout);
        assert!(
            0.0 < between && between < at_the_end,
            "Roboto kerns a space with the T after it: {between} and {at_the_end}"
        );

        let (wrapped, unwrapped, _) =
            shaped(-f64::midpoint(between.into(), at_the_end.into()), 30.0);

        assert_eq!((wrapped, unwrapped), (false, true));
    }

    /// The widest line a paragraph reports is the widest of the lines it keeps, as
    /// they are set: trailing spaces hang, letters are spaced and justified lines
    /// are stretched.
    #[test]
    fn the_widest_line_is_the_widest_kept_line() {
        const PROSE: &str = "A paragraph long enough to wrap onto several lines at a narrow width.";
        let spaced = TextStyle::new()
            .with_letter_spacing(1.5)
            .with_word_spacing(3.0);
        let cut = "a\nlonger than it\nand the longest line";
        let mut ctx = TextContext::new(&FontCollection::new());
        for (name, text, style, text_align, max_lines) in [
            ("plain", PROSE, None, TextAlign::Start, None),
            ("spaced", PROSE, Some(spaced), TextAlign::Start, None),
            ("justified", PROSE, None, TextAlign::Justify, None),
            ("centred", PROSE, None, TextAlign::Center, None),
            ("cut", cut, None, TextAlign::Start, Some(2)),
        ] {
            let spans = [(text.to_owned(), style)];
            for width in [96.0, 140.0, 320.0] {
                let layout = ctx
                    .shape(&ParagraphSpec {
                        spans: &spans,
                        inline_boxes: &[],
                        default_style: None,
                        font_size: 16.0,
                        font_weight_adjustment: 0,
                        max_width: Some(width),
                        min_width: width,
                        text_align,
                        line_height: None,
                        direction: TextDirection::Ltr,
                        max_lines,
                        wrap: true,
                        overflow: TextOverflow::Visible,
                        max_height: None,
                    })
                    .expect("the fixture shapes");
                let lines = layout.line_metrics();
                let widest = lines.iter().map(|line| line.width).fold(0.0, f64::max);
                let reported = layout.metrics().max_line_width;
                assert!(
                    (reported - widest).abs() < 0.01,
                    "{name} at {width}: {reported} for {widest}"
                );
            }
        }
    }

    /// A painted paragraph holds the text of the shaping it was painted
    /// from, shared, and so does one painted after
    /// the shaping is broken again at another width.
    #[test]
    fn a_painted_paragraph_shares_its_shaping_text() {
        let fonts = FontCollection::new();
        let words = spans(&["Some words ", "that wrap here"]);
        let mut ctx = TextContext::new(&fonts);
        let layout = ctx.shape(&spec(&words, 400.0)).expect("the fixture shapes");
        let painted = layout.to_shaped();
        assert!(std::sync::Arc::ptr_eq(&painted.text, &layout.shaping.text));
        assert_eq!(painted.text(), "Some words that wrap here");
        let text = std::sync::Arc::clone(&layout.shaping.text);
        let narrow = ctx
            .relayout(
                &spec(&words, 60.0),
                Some(Dropped::Shaping(layout)),
                super::Purpose::Measure,
            )
            .expect("the fixture breaks again");
        assert!(narrow.metrics().line_count > 1, "the fixture wraps at 60");
        assert!(
            std::sync::Arc::ptr_eq(&narrow.shaping.text, &text),
            "breaking again keeps the text"
        );
        assert!(std::sync::Arc::ptr_eq(&narrow.to_shaped().text, &text));
    }

    /// A `before` shaped from other spans is shaped again, never broken
    /// again: other text, the same text split into other spans, or another span
    /// count. One an ellipsis cut holds the whole text, and is broken again as any is.
    #[test]
    fn a_layout_of_other_spans_is_shaped_again() {
        let fonts = FontCollection::new();
        let wanted = spans(&["Some words ", "that wrap here"]);
        let three = spans(&["Some ", "words ", "that wrap here"]);
        let pairs = [
            (&wanted, spans(&["Other words ", "that wrap here"])),
            (&wanted, spans(&["Same words ", "that wrap here"])),
            (&wanted, spans(&["Some words that", " wrap here"])),
            (&wanted, spans(&["Some words that wrap here"])),
            (&wanted, spans(&["Some words ", "that wrap here", ""])),
            (&three, spans(&["Some ", "words that", " wrap here"])),
        ];
        for (wanted, other) in &pairs {
            let mut ctx = TextContext::new(&fonts);
            let before = ctx.shape(&spec(other, 300.0)).expect("the fixture shapes");
            let shaped = ctx.shaped;
            let after = ctx
                .relayout(
                    &spec(wanted, 90.0),
                    Some(Dropped::Shaping(before)),
                    super::Purpose::Measure,
                )
                .expect("the fixture shapes");
            assert_eq!(ctx.shaped - shaped, 1, "{other:?} is shaped again");
            assert_eq!(laid_out(&after), fresh(&fonts, &spec(wanted, 90.0)));
        }

        let mut ctx = TextContext::new(&fonts);
        let mut cut = spec(&wanted, 60.0);
        cut.max_lines = Some(1);
        cut.overflow = TextOverflow::Ellipsis;
        let before = ctx.shape(&cut).expect("the fixture shapes");
        assert!(before.is_truncated(), "the fixture is cut");
        let shaped = ctx.shaped;
        let mut wide = cut;
        wide.max_width = Some(400.0);
        let after = ctx
            .relayout(
                &wide,
                Some(Dropped::Shaping(before)),
                super::Purpose::Measure,
            )
            .expect("the fixture shapes");
        assert_eq!(ctx.shaped, shaped, "a cut text is not shaped again");
        assert_eq!(laid_out(&after), fresh(&fonts, &wide));
    }

    /// A `before` the shape cache still holds is broken again from a copy of
    /// its shaping, not shaped again, and the cache's shaping stays as it
    /// was.
    #[test]
    fn a_layout_the_cache_holds_is_broken_from_a_copy() {
        let fonts = FontCollection::new();
        let text = spans(&["Kept twice, shared on the third layout"]);
        let mut ctx = TextContext::new(&fonts);
        for _ in 0..2 {
            ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
        }
        let held = ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
        let shaped = ctx.shaped;
        let after = ctx
            .relayout(
                &spec(&text, 90.0),
                Some(Dropped::Shaping(held)),
                super::Purpose::Measure,
            )
            .expect("the fixture shapes");
        assert_eq!(ctx.shaped, shaped);
        assert_eq!(laid_out(&after), fresh(&fonts, &spec(&text, 90.0)));
        let again = ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
        assert_eq!(laid_out(&again), fresh(&fonts, &spec(&text, 300.0)));
    }

    #[test]
    fn an_ellipsis_on_an_empty_line_keeps_the_break_above_it() {
        let fonts = FontCollection::new();
        let text = spans(&["abc\n\nhello"]);
        let mut s = spec(&text, 300.0);
        s.max_lines = Some(2);
        s.overflow = TextOverflow::Ellipsis;
        let mut ctx = TextContext::new(&fonts);
        let layout = ctx.shape(&s).expect("the fixture shapes");
        assert_eq!(
            layout.line_metrics().len(),
            2,
            "empty second line must keep the first line's break intact"
        );
    }

    #[test]
    fn shape_cache_shares_layout_across_paint_only_decoration_changes() {
        use crate::typography::TextDecoration;

        let fonts = FontCollection::new();
        let plain = vec![("Hover link".to_owned(), Some(TextStyle::new()))];
        let underlined = vec![(
            "Hover link".to_owned(),
            Some(TextStyle::new().with_decoration(TextDecoration::UNDERLINE)),
        )];
        let mut ctx = TextContext::new(&fonts);
        for _ in 0..2 {
            ctx.shape(&spec(&plain, 300.0)).expect("the fixture shapes");
        }
        let shaped_before = ctx.shaped;
        ctx.shape(&spec(&underlined, 300.0))
            .expect("the fixture shapes");
        assert_eq!(
            ctx.shaped, shaped_before,
            "paint-only decoration change must hit the cached shaped layout"
        );
    }

    #[test]
    fn shape_cache_rejects_oversized_truncated_spec_before_evicting_cache() {
        let fonts = FontCollection::new();
        let small = spans(&["Cached label"]);
        let huge = vec![("x".repeat(64 * 1024), None)];
        let mut huge_spec = spec(&huge, 80.0);
        huge_spec.max_lines = Some(1);
        huge_spec.overflow = TextOverflow::Ellipsis;
        let mut ctx = TextContext::new(&fonts);
        for _ in 0..2 {
            ctx.shape(&spec(&small, 300.0)).expect("the fixture shapes");
        }
        for _ in 0..2 {
            ctx.shape(&huge_spec).expect("the fixture shapes");
        }
        let shaped_before_huge = ctx.shaped;
        ctx.shape(&huge_spec).expect("the fixture shapes");
        assert!(
            ctx.shaped > shaped_before_huge,
            "oversized truncated spec must not be cached"
        );
        let shaped_before_small = ctx.shaped;
        ctx.shape(&spec(&small, 300.0)).expect("the fixture shapes");
        assert_eq!(
            ctx.shaped, shaped_before_small,
            "oversized truncated spec must not evict existing cached entries"
        );
    }
}
