//! A shaped paragraph: what it holds and what it answers.
//!
//! [`ParagraphSpec`] says what is laid out. `shaper` shapes it on a UI runtime's
//! [`TextContext`](crate::text_layout::TextContext) (ADR-0416 §1): one ranged builder per
//! paragraph, the defaults first, then each span's style over its byte range. The
//! [`ParagraphLayout`] it makes answers the paragraph's metrics, and turns into the
//! [`ShapedParagraph`] the display list carries, so the paragraph paints from the shaping
//! that measured it.

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use parley::Alignment;

use super::caret::PlacedLines;
use super::glyph_fills::GlyphFills;
use super::indent::{After, box_for};
use super::inline_box::{self, InlineBoxSpec};
use super::shape_cache::{KeptShaping, LentParagraph, Shaping};
use super::stable_widths::{StableWidths, steps_back};
use crate::display_list::{OwnFill, ShapedFamily, ShapedParagraph, SpanDescription};
use crate::text_layout::TextLayoutResult;
use crate::typography::{TextLanguage, TextWrap};

mod along;
mod balance;
mod bold_advance;
mod box_rects;
mod breaking;
mod cutting;
mod decoration;
mod display;
mod family;
mod hyphen;
mod kept_line;
mod kept_lines;
mod label;
mod line_boxes;
mod line_ink;
mod prepared;
mod shaper;
mod shifted;
mod shown;
mod spec;
mod style_properties;
mod text_box;
mod validity;
mod widths;
use balance::{is_balanced, narrowest_width};
pub(super) use breaking::longest_line;
use breaking::{allocated, break_above, break_width, trim_hard_breaks};
use cutting::Cutting;
use decoration::SpanEnds;
pub(crate) use decoration::{ClusterSite, DecoratedStretch, DecorationMetrics, LinePlacement};
pub(super) use hyphen::{Hyphen, Hyphenated, SOFT_HYPHEN, narrowest_with_hyphens};

#[cfg(test)]
pub(crate) use family::holds_exactly;
pub(super) use kept_line::KeptLine;
pub(super) use kept_lines::KeptLines;
pub(super) use label::Label;
pub(crate) use line_ink::LineBand;
pub(crate) use prepared::PreparedStyles;
use shaper::one_break_per_crlf;
pub(crate) use shaper::{Purpose, ReusableShaping};
use shown::ShownLine;
pub(super) use shown::Shows;
pub use spec::ParagraphSpec;
use spec::set_one_line_box;
use widths::CountedLines;
pub(crate) use widths::ReflowOutcome;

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
    /// Where the lines end.
    wrap: TextWrap,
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
    counted_lines: Option<Box<CountedLines>>,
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
    /// The same of a span `len` bytes long.
    fn of_length(&self, len: usize) -> Self {
        Self {
            len,
            ..self.clone()
        }
    }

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
        let counted = self
            .counted_lines
            .as_ref()
            .map(|counted_lines| counted_lines.total);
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

    /// The language it was shaped in where its spans name none.
    pub(crate) fn language(&self) -> Option<TextLanguage> {
        self.shaping.language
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

    /// The paragraph's narrowest and widest widths: `(min, max)`, where min
    /// takes every soft break (the widest unbreakable run) and max takes
    /// none (the single-line width). Independent of the width it was broken
    /// at and of `max_lines`. Where an ellipsis may stand for some of the text, the
    /// narrowest has room for it on a line that stands in, or for the whole text where that is
    /// narrower.
    #[must_use]
    pub fn content_widths(&self) -> (f64, f64) {
        if self.shaping.text.is_empty() {
            let caret = f64::from(self.shaping.indent().of_line(After::Nothing));
            return (caret, caret);
        }
        let (min, max) = self.shaping.content_widths();
        let ellipsis = self.cutting.as_ref().map_or(0.0, |cutting| {
            box_for(cutting.ellipsis_width, self.shaping.indent().amount())
        });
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

    /// Whether it is held as a label whose lines are found at most widths without a shaping (ADR-0638).
    pub(crate) fn breaks_itself(&self) -> bool {
        self.shaping.label().is_some_and(Label::breaks_itself)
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
            counted_lines: self
                .counted_lines
                .as_deref()
                .map(|counted_lines| Box::new(counted_lines.to_measure())),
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

impl fmt::Debug for ParagraphLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParagraphLayout")
            .field("text", &self.shaping.text)
            .field("lines", &self.lines.count)
            .finish_non_exhaustive()
    }
}

/// What Parley takes for the brush a span is painted with: nothing. A fill moves no
/// glyph, so it is given to a painting (`GlyphFills`) and never to the shaper, which
/// splits the runs of a line at each brush.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoBrush;

/// The buffers of a layout nothing reads any more, to shape another text into.
pub(crate) struct ShapingBuffers(Arc<Shaping>);

impl ParagraphLayout {
    /// What of the layout another text is shaped into.
    pub(crate) fn into_buffers(self) -> ShapingBuffers {
        ShapingBuffers(self.shaping)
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

#[cfg(test)]
mod relayout_tests;
#[cfg(test)]
mod tests;
