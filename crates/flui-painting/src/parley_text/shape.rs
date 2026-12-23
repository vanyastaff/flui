//! Shaping a paragraph on a UI runtime's [`TextContext`] (ADR-0416 §1).
//!
//! One ranged builder per paragraph: the defaults first, then each span's
//! style over its byte range. The result answers the paragraph's metrics,
//! and turns into the [`ShapedParagraph`] the display list carries, so the
//! paragraph paints from the shaping that measured it.

use std::borrow::Cow;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use super::caret::PlacedLine;
use super::line_ends::{LineEnds, Lines, lines_reach};
use super::shape_cache::{HeldShaping, Shaping};
use super::stable_widths::{StableWidths, break_lines, steps_back};
use crate::display_list::ShapedParagraph;
use crate::display_list::{GenericFamily as Generic, ShapedFamily, SpanDescription};

use crate::styling::Color;
use crate::text_boundaries::is_line_break;
use crate::typography::{FontStyle, OpenTypeTag, TextAlign, TextStyle};
use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use parley::fontique::Collection;
use parley::layout::PositionedLayoutItem;
use parley::setting::{FontFeature, FontVariation, Tag};
use parley::style::{
    FontFamily, FontFamilyName, FontFeatures, FontStyle as ParleyFontStyle, FontVariations,
    FontWeight, GenericFamily, LineHeight, OverflowWrap, StyleProperty,
};
use parley::{Alignment, AlignmentOptions, BaseDirection, Layout};
use smallvec::SmallVec;

use crate::text_layout::font_resolve::{Family, resolve_family_name};
use crate::text_layout::{TextContext, TextLayoutError, TextLayoutResult, paint_color};

mod display;
mod widths;
pub(super) use display::InkBox;
use widths::Counted;
pub(crate) use widths::Moved;

/// What one paragraph is shaped from.
#[derive(Clone, Copy, Debug)]
pub struct ParagraphSpec<'a> {
    /// The styled spans, in order; their texts concatenate to the paragraph.
    /// Each span's style is already merged over its ancestors'.
    pub spans: &'a [(String, Option<TextStyle>)],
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
    /// What ends the last kept line when lines are dropped; `None` or empty
    /// cuts the text at that line's end. The ellipsis takes the style of the
    /// last span it follows, and text is dropped from the end of the line
    /// until the line and the ellipsis fit `max_width`.
    pub ellipsis: Option<&'a str>,
}

/// A shaped, line-broken paragraph.
///
/// Measurement, paint and the caret queries (`caret`, `position_at`,
/// `boxes`, `line_metrics`, `word_boundary`) all read this one shaping. At another
/// width its size comes from sums over it, and its lines are placed once one of the
/// others reads where they stand (ADR-0491).
pub struct ParagraphLayout {
    /// The layout, its text, its spans and their run colours, which a kept
    /// paragraph shares with the shape cache.
    pub(super) shaping: HeldShaping,
    pub(super) lines: KeptLines,
    alignment_width: f32,
    /// How the box's width places the lines; `None` where it places none, as in
    /// left-aligned, left-to-right text.
    alignment: Option<Alignment>,
    /// How many lines are kept at most, whether an ellipsis is set in the place of
    /// the ones past it, and whether there were any.
    max_lines: Option<NonZeroUsize>,
    cuts: bool,
    dropped: bool,
    /// Whether an ellipsis replaced dropped lines; the layout itself then
    /// holds only the kept ones.
    pub(super) ellipsized: bool,
    /// Where the kept text ends: before an appended ellipsis, or at the end
    /// of the last kept line (its hard break left out) when lines are
    /// dropped. Caret and hit queries never reach past it.
    pub(super) kept_text: usize,
    /// The kept lines' clusters where they are painted, for the caret
    /// queries; built on the first one.
    pub(super) placed: OnceLock<Box<[PlacedLine]>>,
    /// The kept lines by run and grapheme, for `TextPainter::line_layouts`;
    /// built on the first query.
    pub(super) line_layouts: OnceLock<Box<[crate::typography::TextLineLayout]>>,
    /// The colour each paint run paints with when a recolour replaced the
    /// shaped ones ([`Shaping::run_colors`]): a colour is not shaped, so
    /// [`recolor`](Self::recolor) gives the runs new ones beside the layout.
    recolored: Option<Box<[Option<Color>]>>,
    /// How many spans the paragraph was shaped from: the length a
    /// recolour's colours must have.
    source_spans: usize,
    /// The widths that break the lines it has now.
    stable_widths: StableWidths,
    /// The lines, where they were counted and the shaping's layout has others.
    counted: Option<Box<Counted>>,
    /// Set once something has read where the lines stand.
    read: OnceLock<()>,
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
    /// The family it was shaped in, held as [`ShapedFamily`]'s two parts so that the
    /// generic sits in the padding beside `italic`.
    family_name: Option<crate::typography::FontFamilyName>,
    generic_family: Generic,
    weight: f32,
    italic: bool,
    size: Option<f32>,
    /// The paragraph span this one stands for: itself, or for an ellipsis
    /// the span whose style it takes.
    source: usize,
    /// The paint run it paints in; `None` for an empty span, which paints
    /// nothing.
    paint_run: Option<usize>,
}

impl ShapedSpan {
    /// What [`ShapedParagraph::describe_spans`] prints for this span, with
    /// `color` where its run paints in another colour than the paragraph
    /// command's.
    fn description(&self, color: Option<Color>) -> SpanDescription {
        SpanDescription {
            len: self.len,
            family: ShapedFamily {
                name: self.family_name.clone(),
                generic: self.generic_family,
            },
            weight: self.weight,
            italic: self.italic,
            size: self.size,
            color,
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
}

impl KeptLines {
    /// The first `count` lines of `layout`, which reach `reach`
    /// ([`lines_reach`]); a paragraph without a line stands `line_height` tall.
    fn of(layout: &Layout<SpanBrush>, count: usize, reach: f32, line_height: f32) -> Self {
        let Some(first) = layout.get(0) else {
            return Self {
                count,
                reach,
                widest: 0.0,
                height: line_height,
                line_height,
                alphabetic_baseline: line_height * 0.8,
                ideographic_baseline: line_height,
            };
        };
        let first = first.metrics();
        Self {
            count,
            reach,
            widest: reach,
            height: summed_height(
                layout
                    .lines()
                    .take(count)
                    .map(|line| line.metrics().line_height),
            ),
            line_height: first.line_height,
            alphabetic_baseline: first.baseline,
            ideographic_baseline: first.block_max_coord,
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
        Self {
            count,
            reach,
            widest: reach,
            height: summed_height(std::iter::repeat_n(self.line_height, count)),
            ..self
        }
    }

    /// The baselines of the first and the last kept line, where every line has the
    /// first one's box.
    fn baselines(&self) -> (f32, f32) {
        let above = self.count.saturating_sub(1);
        let top = summed_height(std::iter::repeat_n(self.line_height, above));
        (self.alphabetic_baseline, top + self.alphabetic_baseline)
    }

    /// The lines once `layout` is justified: a line's metrics say how wide its
    /// text is, and its clusters how wide it is set.
    fn justified(self, layout: &Layout<SpanBrush>) -> Self {
        Self {
            widest: layout
                .lines()
                .take(self.count)
                .map(|line| ParagraphLayout::visible_line_width(&line))
                .fold(0.0_f32, f32::max),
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
            truncated: self.dropped,
        }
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
        let layout = &self.shaping.layout;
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
                ..KeptLines::of(layout, count, self.lines.reach, self.lines.line_height)
            }
        };
        self.placed = OnceLock::new();
        self.line_layouts = OnceLock::new();
        true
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

    /// Whether the shaping holds the whole of `paragraph`'s spans, span by
    /// span. An ellipsis takes the style of the span it follows, so a cut
    /// layout does not even where its text and span lengths happen to be
    /// `paragraph`'s.
    fn holds_whole(&self, paragraph: &ParagraphSpec<'_>) -> bool {
        !self.ellipsized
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

    pub(super) fn visible_line_width(line: &parley::layout::Line<'_, SpanBrush>) -> f32 {
        let advance: f32 = line
            .runs()
            .map(|run| run.clusters().map(|cluster| cluster.advance()).sum::<f32>())
            .sum();
        advance - line.metrics().hanging_advance
    }

    /// The paragraph's narrowest and widest widths: `(min, max)`, where min
    /// takes every soft break (the widest unbreakable run) and max takes
    /// none (the single-line width). Independent of the width it was broken
    /// at and of `max_lines`.
    #[must_use]
    pub fn content_widths(&self) -> (f64, f64) {
        if self.shaping.text.is_empty() {
            return (0.0, 0.0);
        }
        let (min, max) = self.shaping.content_widths;
        (f64::from(min), f64::from(max))
    }

    /// [`Self::content_widths`] of the text as its spans give it, or `None`
    /// when the paragraph was ellipsized: its shaped text is then the kept
    /// prefix and the ellipsis, not the spans.
    ///
    /// Shaping does not depend on the width the lines break at nor on
    /// `max_lines`, so a paragraph that was not ellipsized answers what a
    /// separate unconstrained shaping of the same spans would.
    #[must_use]
    pub(crate) fn authored_content_widths(&self) -> Option<(f64, f64)> {
        (!self.ellipsized).then(|| self.content_widths())
    }

    /// The paragraph as the display list carries it: its kept lines' glyph
    /// runs, each naming its face by blob. It is as high as the metrics say, and
    /// as wide unless the lines sit at the left of the box whatever its width:
    /// then it is as wide as they are ([`ShapedParagraph::size`]).
    ///
    /// `root` is the colour the paragraph command paints with; a run whose
    /// span colour equals it carries none of its own, so a root-only recolour
    /// repaints without reshaping.
    ///
    /// Lines use Parley's alignment in the allocated paragraph box. These
    /// same offsets and cluster advances are used by the caret queries.
    #[must_use]
    pub fn to_shaped(&self, root: Option<Color>) -> ShapedParagraph {
        self.shaped_with(root, self.run_colors(), None)
    }

    /// [`to_shaped`](Self::to_shaped), shared: a kept paragraph with the run
    /// colours it was shaped with is built once per root colour and handed
    /// to every layout of it.
    pub(crate) fn painted(&self, root: Option<Color>) -> Arc<ShapedParagraph> {
        if self.recolored.is_some() || self.counted.is_some() {
            return Arc::new(self.to_shaped(root));
        }
        self.shaping.painted(root, || self.to_shaped(root))
    }

    /// The colour each paint run paints with: a recolour's, else the shaped
    /// ones.
    pub(super) fn run_colors(&self) -> &[Option<Color>] {
        self.recolored
            .as_deref()
            .unwrap_or(&self.shaping.run_colors)
    }

    /// The glyphs of the paragraph spans `casts` names, as the shadow they
    /// cast draws them (ADR-0309 §3): every run colour cleared. A glyph
    /// belongs to the span its cluster starts in, so spans that share a
    /// Parley run (they differ only in paint) still cast apart. `None` when
    /// no kept glyph is cast.
    pub(crate) fn silhouette(&self, casts: &dyn Fn(usize) -> bool) -> Option<ShapedParagraph> {
        let paragraph = self.shaped_with(None, &[], Some(casts));
        (!paragraph.glyphs.is_empty()).then_some(paragraph)
    }

    /// The span backgrounds over the kept lines, the ellipsis included: one
    /// rectangle per stretch of adjacent clusters on one line whose
    /// paragraph span `fill` gives the same colour, as tall as the line box
    /// (ADR-0309 §2). A hard break paints nothing.
    pub(crate) fn backgrounds(
        &self,
        fill: &dyn Fn(usize) -> Option<Color>,
    ) -> Vec<(Rect<f64>, Color)> {
        let sources = SpanSourceMap::of(&self.shaping.spans);
        let mut out: Vec<(Rect<f64>, Color)> = Vec::new();
        for line in self.layout().lines().take(self.kept()) {
            let metrics = line.metrics();
            let (top, bottom) = (metrics.block_min_coord, metrics.block_max_coord);
            let mut x = metrics.offset + metrics.inline_min_coord;
            let mut open: Option<(f32, f32, Color)> = None;
            let mut close = |open: &mut Option<(f32, f32, Color)>| {
                if let Some((left, right, color)) = open.take() {
                    out.push((
                        Rect::from_ltrb(
                            f64::from(left),
                            f64::from(top),
                            f64::from(right),
                            f64::from(bottom),
                        ),
                        color,
                    ));
                }
            };
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let (left, right) = (x, x + cluster.advance());
                    x = right;
                    let color = (!cluster.is_hard_line_break())
                        .then(|| sources.at(cluster.text_range().start))
                        .flatten()
                        .and_then(fill);
                    match (&mut open, color) {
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
            }
            close(&mut open);
        }
        out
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
        let sources = SpanSourceMap::of(&self.shaping.spans);
        let mut out: Vec<DecoratedStretch<V>> = Vec::new();
        for line in self.layout().lines().take(self.kept()) {
            let metrics = line.metrics();
            let baseline = f64::from(metrics.baseline);
            let trailing = self.trailing_whitespace_start(line.text_range());
            let mut x = metrics.offset + metrics.inline_min_coord;
            let mut open: Option<(DecoratedStretch<V>, f32)> = None;
            for run in line.runs() {
                let size = run.font_size();
                let run_metrics = DecorationMetrics::of(run.font_metrics(), size);
                for cluster in run.visual_clusters() {
                    let (left, right) = (x, x + cluster.advance());
                    x = right;
                    let start = cluster.text_range().start;
                    let value = (start < trailing)
                        .then(|| sources.shaped_span_at(start))
                        .flatten()
                        .and_then(|shaped| {
                            let span = self.shaping.spans.get(shaped)?;
                            decorate(ClusterSite {
                                span: span.source,
                                text_byte: (start < self.kept_text).then_some(start),
                                glyph: span
                                    .paint_run
                                    .and_then(|run| self.run_colors().get(run).copied().flatten()),
                            })
                        });
                    match (&mut open, value) {
                        (Some((stretch, largest)), Some(value))
                            if stretch.value == value
                                && (stretch.right - f64::from(left)).abs() < 1e-3 =>
                        {
                            stretch.right = f64::from(right);
                            if size > *largest {
                                *largest = size;
                                stretch.metrics = run_metrics;
                            }
                        }
                        (_, Some(value)) => {
                            out.extend(open.take().map(|(stretch, _)| stretch));
                            open = Some((
                                DecoratedStretch {
                                    left: f64::from(left),
                                    right: f64::from(right),
                                    baseline,
                                    metrics: run_metrics,
                                    value,
                                },
                                size,
                            ));
                        }
                        (_, None) => out.extend(open.take().map(|(stretch, _)| stretch)),
                    }
                }
            }
            out.extend(open.take().map(|(stretch, _)| stretch));
        }
        out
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

    /// The paint runs' colours when the paragraph's spans, in the order it
    /// was shaped from, paint `colors`, or `None` when they do not fit this
    /// layout: a different number of spans, or two spans that share a paint
    /// run given different colours, which only a new layout can split.
    fn recolored_runs(&self, colors: &[Option<Color>]) -> Option<Box<[Option<Color>]>> {
        if colors.len() != self.source_spans {
            return None;
        }
        let mut runs: Vec<Option<Option<Color>>> = vec![None; self.run_colors().len()];
        for span in &self.shaping.spans {
            let Some(run) = span.paint_run else {
                continue;
            };
            let color = *colors.get(span.source)?;
            let slot = runs.get_mut(run)?;
            match slot {
                Some(set) if *set != color => return None,
                Some(_) => {}
                None => *slot = Some(color),
            }
        }
        runs.into_iter()
            .collect::<Option<Vec<Option<Color>>>>()
            .map(Vec::into_boxed_slice)
    }

    /// Gives the paragraph's spans the colours `colors` (one per span it
    /// was shaped from, as [`span_paint_color`] resolves them) without
    /// shaping: what [`painted`](Self::painted) builds from now on paints with
    /// them. `false`, and the layout unchanged, when the colours do not fit its
    /// paint runs ([`recolored_runs`](Self::recolored_runs)).
    pub(crate) fn recolor(&mut self, colors: &[Option<Color>]) -> bool {
        let Some(runs) = self.recolored_runs(colors) else {
            return false;
        };
        // The shaped colours need no copy beside them.
        self.recolored = (*runs != *self.shaping.run_colors).then_some(runs);
        true
    }

    /// A copy of this paragraph that shares its shaping, which is shared from
    /// now on (the context's shape cache keeps one). A recolour is copied;
    /// the caret and line queries are built again on the copy's first use.
    pub(super) fn share(&mut self) -> Self {
        Self {
            shaping: HeldShaping::Shared(self.shaping.share()),
            lines: self.lines,
            alignment_width: self.alignment_width,
            alignment: self.alignment,
            max_lines: self.max_lines,
            cuts: self.cuts,
            dropped: self.dropped,
            ellipsized: self.ellipsized,
            kept_text: self.kept_text,
            placed: OnceLock::new(),
            line_layouts: OnceLock::new(),
            recolored: self.recolored.clone(),
            source_spans: self.source_spans,
            stable_widths: self.stable_widths,
            counted: None,
            read: OnceLock::new(),
        }
    }
}

/// The paragraph span a byte of the shaped text belongs to: the shaped
/// spans' ends, in order, and the paragraph span each stands for (an
/// ellipsis stands for the span whose style it takes).
struct SpanSourceMap {
    ends: Vec<usize>,
    sources: Vec<usize>,
}

impl SpanSourceMap {
    fn of(spans: &[ShapedSpan]) -> Self {
        let mut end = 0_usize;
        let ends = spans
            .iter()
            .map(|span| {
                end = end.saturating_add(span.len);
                end
            })
            .collect::<Vec<usize>>();
        let sources = spans.iter().map(|span| span.source).collect::<Vec<usize>>();
        Self { ends, sources }
    }

    /// The paragraph span byte `byte` of the shaped text belongs to.
    fn at(&self, byte: usize) -> Option<usize> {
        self.sources.get(self.shaped_span_at(byte)?).copied()
    }

    /// The shaped span byte `byte` of the shaped text belongs to, by its
    /// index in the layout's spans.
    fn shaped_span_at(&self, byte: usize) -> Option<usize> {
        let index = self.ends.partition_point(|&end| end <= byte);
        (index < self.ends.len()).then_some(index)
    }
}

/// A cluster a decoration may be drawn along, as
/// [`ParagraphLayout::decorated_stretches`] asks about it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClusterSite {
    /// The paragraph span the cluster belongs to; an ellipsis belongs to the
    /// span whose style it takes.
    pub(crate) span: usize,
    /// The cluster's first byte in the paragraph's text; `None` for the
    /// ellipsis, which is not in it.
    pub(crate) text_byte: Option<usize>,
    /// The colour the cluster's glyphs paint in; `None` paints the
    /// paragraph's root colour.
    pub(crate) glyph: Option<Color>,
}

/// One stretch of one line a decoration is drawn along, in the paragraph's
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecoratedStretch<V> {
    pub(crate) left: f64,
    pub(crate) right: f64,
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
fn set_one_line_box(paragraph: &ParagraphSpec<'_>, spans: &[(String, Option<TextStyle>)]) -> bool {
    let height = |style: Option<&TextStyle>| {
        let of = |style: Option<&TextStyle>| style.and_then(|style| style.height);
        of(style).or_else(|| of(paragraph.default_style))
    };
    let laid_out_alike = |one: Option<&TextStyle>, other: Option<&TextStyle>| match (one, other) {
        (Some(one), Some(other)) => one.layout_affecting_eq(other),
        (one, other) => one.is_none() && other.is_none(),
    };
    let mut spans = spans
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
fn placing_alignment(layout: &Layout<SpanBrush>, spec: &ParagraphSpec<'_>) -> Option<Alignment> {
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

/// Confines Parley's public line-width escape hatch to allocation alignment:
/// aligns the lines, broken at `cap`, in a box `width` wide.
/// The shaped clusters are reused; this repeats line breaking, not shaping.
/// Parley aligns the lines when the breaker finishes, so the alignment is set first.
fn align_allocated_lines(
    layout: &mut Layout<SpanBrush>,
    alignment: Alignment,
    cap: f32,
    width: f32,
) {
    layout.set_alignment(alignment, AlignmentOptions::default());
    let mut breaker = layout.break_lines();
    breaker.state_mut().set_layout_max_advance(cap);
    breaker.state_mut().set_line_max_advance(cap);
    while breaker.break_next().is_some() {
        breaker.set_prior_line_width(width);
    }
    breaker.finish();
}

/// The paint run a glyph run belongs to: an index into its layout's run
/// colours, not the colour itself, so recolouring a span changes no style
/// Parley shaped with. Parley splits shaping items only on font properties,
/// never on the brush, so the index splits glyph runs where colours differ
/// and shapes nothing differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpanBrush(usize);

/// The colour a span styled `style` paints with in a paragraph whose
/// default style is `default`: its own, or the default's where it sets
/// none. The one rule shaping and a recolour both use.
pub(crate) fn span_paint_color(
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
) -> Option<Color> {
    style
        .and_then(paint_color)
        .or_else(|| default.and_then(paint_color))
}

/// Which paragraph span each span handed to `shape_spans` stands for.
#[derive(Clone, Copy, Debug)]
enum SpanSources {
    /// The paragraph's own spans, in order.
    Own,
    /// The first `prefix` spans are the paragraph's own, cut at the
    /// ellipsis; the ellipsis after them takes the style of span
    /// `ellipsis`.
    Ellipsized { prefix: usize, ellipsis: usize },
}

impl SpanSources {
    fn source(self, index: usize) -> usize {
        match self {
            Self::Own => index,
            Self::Ellipsized { prefix, ellipsis } => {
                if index < prefix {
                    index
                } else {
                    ellipsis
                }
            }
        }
    }
}

/// A layout and what it was shaped from.
struct Shaped {
    layout: Layout<SpanBrush>,
    text: Arc<str>,
    spans: Vec<ShapedSpan>,
    run_colors: Vec<Option<Color>>,
    content_widths: (f32, f32),
    steps_back: Option<bool>,
    one_line_box: bool,
    moved: OnceLock<()>,
    ends: OnceLock<Option<Arc<LineEnds>>>,
}

impl Shaped {
    /// Whether a cluster moves the pen back, `paragraph` being what it was
    /// shaped from: one spaced closer than it is wide. A line edge shapes the
    /// clusters beside it on their own, so where letters are set closer than
    /// the font sets them each breaking is asked; otherwise the shaping is, once.
    fn steps_back(&mut self, paragraph: &ParagraphSpec<'_>) -> bool {
        let closer = |style: &TextStyle| {
            [style.letter_spacing, style.word_spacing]
                .into_iter()
                .flatten()
                .any(|spacing| spacing < 0.0)
        };
        let set_closer = paragraph.default_style.is_some_and(closer)
            || paragraph
                .spans
                .iter()
                .any(|(_, style)| style.as_ref().is_some_and(closer));
        if set_closer {
            return steps_back(&self.layout);
        }
        *self
            .steps_back
            .get_or_insert_with(|| steps_back(&self.layout))
    }
}

fn validate_request(paragraph: &ParagraphSpec<'_>) -> Result<(), TextLayoutError> {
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
        .and_then(|style| style.font_size)
        .unwrap_or(f64::from(paragraph.font_size));
    for style in paragraph.default_style.into_iter().chain(
        paragraph
            .spans
            .iter()
            .filter_map(|(_, style)| style.as_ref()),
    ) {
        let size = crate::text_layout::error::font_size(style.font_size.unwrap_or(default_size))?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "check the backend representation"
        )]
        if let Some(height) = style.height {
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
        for spacing in [style.letter_spacing, style.word_spacing]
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
        && paragraph.shaping.layout.lines().all(|line| {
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

/// Refuses a layout that places a glyph nowhere finite. Asked of a new shaping alone:
/// breaking it again moves the clusters between the lines and shapes only the ones at
/// a line's edge anew, in the same faces and sizes, and [`validate_lines`] still
/// refuses a line whose advance or place is not finite.
fn validate_glyphs(paragraph: &ParagraphLayout) -> Result<(), TextLayoutError> {
    let finite = paragraph
        .shaping
        .layout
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
            PositionedLayoutItem::InlineBox(_) => true,
        });
    finite
        .then_some(())
        .ok_or(TextLayoutError::NonFiniteGeometry)
}

impl TextContext {
    /// Keeps `dropped`'s buffers for the next shaping to build into. A
    /// context keeps one; a second is dropped.
    pub(crate) fn recycle(&mut self, dropped: ParagraphLayout) {
        if self.spare_layout.is_none() {
            self.spare_layout = dropped.shaping.into_unshared();
        }
    }

    /// Shapes and line-breaks `paragraph` on this context's fonts.
    pub fn shape(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        self.relayout(paragraph, None)
    }

    /// [`shape`](Self::shape), given `before`: a layout of
    /// `paragraph` on these fonts with every setting but its widths the
    /// same, which the caller no longer reads.
    ///
    /// A width changes only where the lines break, so when `before` still
    /// holds the whole text it shaped (no ellipsis replaced its last line),
    /// that shaping is broken into lines at the new width instead of the
    /// spans being shaped again, as Skia's paragraph breaks its shaped runs
    /// again at a new width, and keeps its lines where that width is one of
    /// their [`StableWidths`]; a shaping the shape cache still holds is copied
    /// first, which costs far less than shaping it. Otherwise its buffers are
    /// kept for the shaping ([`recycle`](Self::recycle)).
    pub(crate) fn relayout(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<ParagraphLayout>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        // A paragraph laid out before from the same spec, on the same fonts,
        // shares that layout (`shape_cache`).
        let generation = self.fonts().generation();
        let miss = match self.shape_cache.find(generation, paragraph) {
            Ok(hit) => {
                if let Some(before) = before {
                    self.recycle(before);
                }
                return Ok(hit);
            }
            Err(miss) => miss,
        };
        let mut layout = self.lay_out(paragraph, before)?;
        self.shape_cache
            .offer(miss, paragraph, &mut layout, &mut self.spare_layout);
        Ok(layout)
    }

    /// [`relayout`](Self::relayout) of a paragraph that no other shares, a block of a
    /// text laid out in blocks: it is neither looked for among the kept paragraphs
    /// nor offered to them, so typing in a long text pushes no label out.
    pub(crate) fn relayout_unshared(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<ParagraphLayout>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        self.lay_out(paragraph, before)
    }

    /// Lays out `paragraph`, a valid request, from `before` as
    /// [`relayout`](Self::relayout) says.
    fn lay_out(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<ParagraphLayout>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        let max_lines = paragraph.max_lines.and_then(NonZeroUsize::new);
        let ellipsis = paragraph.ellipsis.filter(|ellipsis| !ellipsis.is_empty());
        let cuts = ellipsis.is_some();
        let width = break_width(paragraph.max_width);
        let broken = before.and_then(|before| {
            let stable_widths = before.stable_widths;
            // Counted lines stand in no layout: this one was broken at a width before theirs.
            let placed = before.counted.is_none();
            Some((self.shaped_whole(before, paragraph)?, stable_widths, placed))
        });
        let mut shaped_anew = broken.is_none();
        // `before` was aligned as `paragraph` is, which the alignment below sets
        // again for the new lines.
        let (mut shaped, mut stable_widths) =
            if let Some((mut shaped, mut stable_widths, placed)) = broken {
                if !(placed && stable_widths.move_to(width)) {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.rebroken += 1;
                    }
                    let steps_back = shaped.steps_back(paragraph);
                    let (layout, em) = (&mut shaped.layout, paragraph.font_size);
                    stable_widths = break_lines(layout, stable_widths, width, em, steps_back);
                }
                (shaped, stable_widths)
            } else {
                let shaped = self.shape_spans(paragraph, paragraph.spans, SpanSources::Own)?;
                let stable_widths = StableWidths::of(&shaped.layout, width);
                (shaped, stable_widths)
            };
        let whole = shaped.layout.len();
        let mut kept = max_lines.map_or(whole, |limit| limit.get().min(whole));
        let dropped = kept < whole;
        let cut = ellipsis.filter(|_| dropped);
        let mut kept_text = shaped.text.len();
        if let Some(ellipsis) = cut {
            shaped = self.ellipsize(paragraph, &shaped, kept, ellipsis)?;
            shaped_anew = true;
            kept = kept.min(shaped.layout.len());
            kept_text = shaped.text.len() - ellipsis.len();
        } else if dropped && let Some(last) = shaped.layout.get(kept - 1) {
            kept_text = trim_hard_breaks(&shaped.text, last.text_range().end);
        }
        let line_height = paragraph.line_height.unwrap_or(paragraph.font_size * 1.2);
        let alignment = placing_alignment(&shaped.layout, paragraph);
        let justified = alignment == Some(Alignment::Justify);
        let reach = lines_reach(&shaped.layout, &shaped.text, kept, width, justified);
        if reach.of_box {
            stable_widths = StableWidths::only(width);
        }
        let reach = reach.width;
        let alignment_width = paragraph.min_width.max(reach);
        if let Some(alignment) = alignment {
            align_allocated_lines(&mut shaped.layout, alignment, width, alignment_width);
            #[cfg(any(test, feature = "testing"))]
            {
                self.rebroken += 1;
            }
        }
        let mut lines = KeptLines::of(&shaped.layout, kept, reach, line_height);
        if justified {
            lines = lines.justified(&shaped.layout);
        }
        let layout = ParagraphLayout {
            shaping: HeldShaping::Own(Shaping {
                layout: shaped.layout,
                text: shaped.text,
                spans: shaped.spans,
                run_colors: shaped.run_colors.into_boxed_slice(),
                content_widths: shaped.content_widths,
                steps_back: shaped.steps_back,
                one_line_box: shaped.one_line_box,
                moved: shaped.moved,
                ends: shaped.ends,
                ink: OnceLock::new(),
            }),
            lines,
            alignment_width,
            alignment,
            max_lines,
            cuts,
            dropped,
            ellipsized: cut.is_some(),
            kept_text,
            placed: OnceLock::new(),
            line_layouts: OnceLock::new(),
            recolored: None,
            source_spans: paragraph.spans.len(),
            stable_widths,
            counted: None,
            read: OnceLock::new(),
        };
        validate_lines(&layout)?;
        if shaped_anew {
            validate_glyphs(&layout)?;
        }
        Ok(layout)
    }

    /// `before`'s shaping, when it holds the whole of `paragraph`'s spans,
    /// span by span: a copy where the cache shares it. Its buffers are
    /// recycled otherwise. The colours its runs paint with are the ones it paints
    /// now, a recolour's included.
    fn shaped_whole(
        &mut self,
        before: ParagraphLayout,
        paragraph: &ParagraphSpec<'_>,
    ) -> Option<Shaped> {
        if !before.holds_whole(paragraph) {
            self.recycle(before);
            return None;
        }
        let recolored = before.recolored;
        let shaping = before.shaping.into_copy();
        Some(Shaped {
            layout: shaping.layout,
            text: shaping.text,
            spans: shaping.spans,
            run_colors: recolored.unwrap_or(shaping.run_colors).into_vec(),
            content_widths: shaping.content_widths,
            steps_back: shaping.steps_back,
            one_line_box: shaping.one_line_box,
            moved: shaping.moved,
            ends: shaping.ends,
        })
    }

    /// `shaped` cut after its `max_lines`-th line with `ellipsis` appended,
    /// dropping text from the end of that line until the line with the
    /// ellipsis fits the width and no line is added.
    ///
    /// The first cut is a guess from the line's cluster advances. When the
    /// guess does not fit, single-span paragraphs binary-search `0..cut` in
    /// `O(log L)` passes; multi-span paragraphs retreat one character at a time
    /// so style switches across span boundaries stay exact.
    fn ellipsize(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        shaped: &Shaped,
        max_lines: usize,
        ellipsis: &str,
    ) -> Result<Shaped, TextLayoutError> {
        let full = &shaped.text;
        let Some(line) = shaped.layout.get(max_lines - 1) else {
            return self.shape_spans(paragraph, paragraph.spans, SpanSources::Own);
        };
        let line_start = line.text_range().start;
        let mut cut = line.text_range().end;
        if let Some(max_width) = paragraph.max_width {
            let ellipsis_width = {
                let style = style_at(paragraph.spans, cut).cloned();
                let spans = vec![(ellipsis.to_owned(), style)];
                self.shape_spans(paragraph, &spans, SpanSources::Own)?
                    .layout
                    .width()
            };
            // Clusters in logical order: the advance of a logical prefix is
            // its width whatever its visual order.
            let mut clusters: Vec<(std::ops::Range<usize>, f32)> = Vec::new();
            for run in line.runs() {
                for cluster in run.clusters() {
                    clusters.push((cluster.text_range(), cluster.advance()));
                }
            }
            clusters.sort_by_key(|(range, _)| range.start);
            let mut width = 0.0;
            let mut fit = line_start;
            for (range, advance) in clusters {
                width += advance;
                if width + ellipsis_width > max_width {
                    break;
                }
                fit = range.end;
            }
            cut = fit.clamp(line_start, cut);
        }
        // The break that ended the line stays out, or the ellipsis would
        // start a line of its own. Stop at `line_start` so an empty last line
        // does not strip the preceding line's hard break.
        while cut > line_start
            && let Some(c) = full[..cut].chars().next_back()
            && is_line_break(c)
        {
            cut -= c.len_utf8();
        }
        let shape_candidate =
            |ctx: &mut Self, cut: usize| -> Result<(Shaped, bool), TextLayoutError> {
                let mut spans = sliced_spans(paragraph.spans, cut);
                // The sliced spans keep the paragraph's indices; the ellipsis
                // takes the style, and so the source, of the last of them.
                let sources = SpanSources::Ellipsized {
                    prefix: spans.len(),
                    ellipsis: spans.len().saturating_sub(1),
                };
                let style = spans
                    .last()
                    .or(paragraph.spans.first())
                    .and_then(|(_, style)| style.clone());
                spans.push((ellipsis.to_owned(), style));
                let candidate = ctx.shape_spans(paragraph, &spans, sources)?;
                let fits = candidate.layout.len() <= max_lines
                    && paragraph.max_width.is_none_or(|max_width| {
                        candidate.layout.lines().last().is_none_or(|line| {
                            let metrics = line.metrics();
                            metrics.advance - metrics.hanging_advance <= max_width + 1e-3
                        })
                    });
                Ok((candidate, fits))
            };
        let (candidate, fits) = shape_candidate(self, cut)?;
        if fits || cut == 0 {
            return Ok(candidate);
        }
        if paragraph.spans.len() <= 1 {
            // Single-span `fits` is monotonic in `cut`: binary-search char
            // boundaries in `0..cut` in O(log L) passes.
            let cuts: Vec<usize> = full[..cut].char_indices().map(|(i, _)| i).collect();
            let mut lo = 0usize;
            let mut hi = cuts.len();
            let mut best: Option<Shaped> = None;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let (cand, ok) = shape_candidate(self, cuts[mid])?;
                if ok {
                    best = Some(cand);
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if let Some(best) = best {
                return Ok(best);
            }
            return Ok(shape_candidate(self, 0)?.0);
        }
        // Multi-span paragraphs can change ellipsis style across span
        // boundaries, so `fits` is not monotonic in `cut`; retreat char by char.
        loop {
            let Some((previous, _)) = full[..cut].char_indices().next_back() else {
                return Ok(shape_candidate(self, 0)?.0);
            };
            cut = previous;
            let (cand, ok) = shape_candidate(self, cut)?;
            if ok || cut == 0 {
                return Ok(cand);
            }
        }
    }

    /// Shapes `spans` with `paragraph`'s other settings; `sources` names the
    /// paragraph span each of them stands for.
    ///
    /// Adjacent non-empty spans that paint one colour share a paint run, and
    /// each run's index is the brush over its spans, so the run colours are
    /// the layout's to replace without shaping. An empty span paints nothing
    /// and opens no run.
    ///
    /// A run painted with synthetic bold (painting ARCHITECTURE, mapping
    /// decision 10) advances each cluster by the width its outline grows, so
    /// emboldened glyphs keep the face's side bearings instead of crowding:
    /// the spans are shaped again with that width added to their letter
    /// spacing over each such run. Text no style asks to be SemiBold or
    /// heavier is shaped once.
    fn shape_spans(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        spans: &[(String, Option<TextStyle>)],
        sources: SpanSources,
    ) -> Result<Shaped, TextLayoutError> {
        #[cfg(any(test, feature = "testing"))]
        {
            self.shaped += 1;
        }
        let shaped = self.shape_spans_spaced(paragraph, spans, sources, &[])?;
        let advances = bold_advances(
            &shaped.layout,
            spans,
            paragraph.default_style,
            paragraph.font_weight_adjustment,
        );
        if advances.is_empty() {
            return Ok(shaped);
        }
        self.spare_layout = Some(shaped.layout);
        self.shape_spans_spaced(paragraph, spans, sources, &advances)
    }

    /// [`Self::shape_spans`] with each of `advances` set over its byte range.
    fn shape_spans_spaced(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        spans: &[(String, Option<TextStyle>)],
        sources: SpanSources,
        advances: &[BoldAdvance],
    ) -> Result<Shaped, TextLayoutError> {
        let text = self.joined_text(spans);
        let breaks = one_break_per_crlf(&text);

        // Families are resolved against the collection before the builder
        // borrows it (`resolve_family_name`).
        // The properties go into the context's scratch, so a shaping allocates
        // for them only past what an earlier one grew it to.
        let mut style_scratch = std::mem::take(&mut self.style_scratch);
        let mut span_scratch = std::mem::take(&mut self.span_scratch);
        for style in paragraph
            .default_style
            .into_iter()
            .chain(spans.iter().filter_map(|(_, style)| style.as_ref()))
        {
            if let Some(name) = style.font_family.as_deref() {
                self.fonts.report_missing_icon_face(name, || {
                    holds_exactly(&mut self.font_ctx.collection, name)
                });
            }
        }
        let collection = &mut self.font_ctx.collection;
        let default_family = family(collection, None);
        let default_family_name = ShapedFamily::of(collection, None);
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
        let mut shaped_spans = Vec::with_capacity(spans.len());
        // At most one run per span, so boxing the runs reallocates nothing.
        let mut run_colors: Vec<Option<Color>> = Vec::with_capacity(spans.len());
        for (index, (span, style)) in spans.iter().enumerate() {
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
            let paint_run = (!span.is_empty()).then(|| {
                let color = span_paint_color(style.as_ref(), paragraph.default_style);
                if run_colors.last() != Some(&color) {
                    run_colors.push(color);
                }
                run_colors.len() - 1
            });
            // Run 0 is the default brush, which every span starts with.
            if let Some(run) = paint_run.filter(|&run| run > 0) {
                style_scratch.push(StyleProperty::Brush(SpanBrush(run)));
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
            shaped_spans.push(ShapedSpan {
                source: sources.source(index),
                paint_run,
                ..shaped
            });
            span_scratch.push((range, style_scratch.len()));
        }

        // A dropped layout's buffers, when one was handed back: building into
        // them clears what they held and allocates only past their capacity.
        let mut layout = self.spare_layout.take().unwrap_or_default();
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
                |property: StyleProperty<'static, SpanBrush>| match strut.takes(&property) {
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
        builder.build_into(&mut layout, &breaks);
        // Reject overflow before the line breaker consumes derived advances.
        let widths = layout.calculate_content_widths();
        if !widths.min.is_finite() || !widths.max.is_finite() {
            return Err(TextLayoutError::NonFiniteGeometry);
        }
        layout.break_all_lines(paragraph.max_width);
        Ok(Shaped {
            layout,
            content_widths: (widths.min, widths.max),
            steps_back: None,
            one_line_box: set_one_line_box(paragraph, spans),
            moved: OnceLock::new(),
            ends: OnceLock::new(),
            text,
            spans: shaped_spans,
            run_colors,
        })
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
    layout: &Layout<SpanBrush>,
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
                    .and_then(|style| style.letter_spacing)
                    .or_else(|| default.and_then(|style| style.letter_spacing));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Parley's letter spacing is f32, as the span's own is pushed"
                )]
                let own = authored.unwrap_or(0.0) as f32;
                // Parley's own test for spacing that switches the ligatures off.
                let features = (own.abs() < f32::EPSILON).then(|| {
                    let own_features = style
                        .filter(|style| !style.font_features.is_empty())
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
            .and_then(|style| style.font_weight)
            .or_else(|| default.and_then(|style| style.font_weight))
            .map_or(400.0, |weight| f32::from(weight.value()))
    })
}

/// `text` as Parley is handed it: a CR directly before an LF becomes a
/// space, so CR LF breaks the line once, as a lone LF does, where Parley
/// breaks at the CR and again at the LF. The space is the CR's one byte, so
/// every byte offset into the layout (clusters, span lengths, the ellipsis
/// cut) still indexes `text`; as trailing whitespace it adds nothing to the
/// line's width.
fn one_break_per_crlf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", " \n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The style of the last span covering `text[..cut]`, without cloning span text.
fn style_at(spans: &[(String, Option<TextStyle>)], cut: usize) -> Option<&TextStyle> {
    let mut last: Option<&TextStyle> = None;
    let mut base = 0;
    for (text, style) in spans {
        if cut <= base {
            break;
        }
        last = style.as_ref();
        let end = base + text.len();
        if cut < end {
            break;
        }
        base = end;
    }
    last
}

/// The spans covering `text[..cut]`: whole spans before the cut, the span
/// holding it sliced there. `cut` is a char boundary of the concatenation.
fn sliced_spans(
    spans: &[(String, Option<TextStyle>)],
    cut: usize,
) -> Vec<(String, Option<TextStyle>)> {
    let mut out = Vec::new();
    let mut base = 0;
    for (text, style) in spans {
        if cut <= base {
            break;
        }
        let end = base + text.len();
        if cut >= end {
            out.push((text.clone(), style.clone()));
        } else {
            out.push((text[..cut - base].to_owned(), style.clone()));
            break;
        }
        base = end;
    }
    out
}

/// What a span of `len` bytes styled `style` in `family` was shaped with;
/// its source and paint run are the caller's to set.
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
        family_name: family.name,
        generic_family: family.generic,
        weight: adjusted_weight(style, default, adjustment).unwrap_or_else(|| {
            style
                .and_then(|style| style.font_weight)
                .map_or(400.0, |weight| f32::from(weight.value()))
        }),
        italic: style
            .and_then(|style| style.font_style)
            .is_some_and(|font_style| font_style == FontStyle::Italic),
        size: style
            .and_then(|style| style.font_size)
            .map(|size| size as f32),
        source: 0,
        paint_run: None,
    }
}

/// The one family a style is shaped with: FLUI's family rule
/// (`resolve_family_name`) over the families `collection` holds, so an absent
/// name never reaches Parley's fallback walk (flui-painting `ARCHITECTURE.md`,
/// mapping decision 8). Nothing follows it in the list: past that family,
/// Parley walks the collection's fallback families, which a collection fed
/// from the host takes from FLUI's lists for it
/// (`FontCollection::with_host_fonts`).
fn family(
    collection: &mut Collection,
    style: Option<&TextStyle>,
) -> StyleProperty<'static, SpanBrush> {
    let name = match resolve_family_name(style, |name| holds_exactly(collection, name)) {
        Family::Name(name) => FontFamilyName::Named(Cow::Owned(name.as_str().to_owned())),
        Family::Serif => FontFamilyName::Generic(GenericFamily::Serif),
        Family::SansSerif => FontFamilyName::Generic(GenericFamily::SansSerif),
        Family::Cursive => FontFamilyName::Generic(GenericFamily::Cursive),
        Family::Fantasy => FontFamilyName::Generic(GenericFamily::Fantasy),
        Family::Monospace => FontFamilyName::Generic(GenericFamily::Monospace),
    };
    StyleProperty::FontFamily(FontFamily::Single(name))
}

impl ShapedFamily {
    fn of(collection: &mut Collection, style: Option<&TextStyle>) -> Self {
        let generic = match resolve_family_name(style, |name| holds_exactly(collection, name)) {
            Family::Name(name) => {
                return Self {
                    name: Some(name.clone()),
                    generic: Generic::SansSerif,
                };
            }
            Family::Serif => Generic::Serif,
            Family::SansSerif => Generic::SansSerif,
            Family::Cursive => Generic::Cursive,
            Family::Fantasy => Generic::Fantasy,
            Family::Monospace => Generic::Monospace,
        };
        Self {
            name: None,
            generic,
        }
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
                .font_variations
                .iter()
                .any(|variation| (variation.value as f32).is_finite())
        })
        .or(default);
    let axis = variations.and_then(|style| {
        style.font_variations.iter().rev().find_map(|variation| {
            let value = variation.value as f32;
            (variation.axis == OpenTypeTag::WEIGHT && value.is_finite()).then_some(f64::from(value))
        })
    });
    let authored = axis.unwrap_or_else(|| {
        style
            .and_then(|style| style.font_weight)
            .or_else(|| default.and_then(|style| style.font_weight))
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
    fn kind(property: &StyleProperty<'_, SpanBrush>) -> Option<u8> {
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

    fn shapes_the_box(property: &StyleProperty<'_, SpanBrush>) -> bool {
        Self::kind(property).is_some()
    }

    fn of(first_text: &[StyleProperty<'static, SpanBrush>]) -> Self {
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
    fn takes(&mut self, property: &StyleProperty<'_, SpanBrush>) -> bool {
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
    fn unset_by_root(&self) -> impl Iterator<Item = StyleProperty<'static, SpanBrush>> {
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
    properties: &mut Vec<StyleProperty<'static, SpanBrush>>,
) {
    let adjusted = adjusted_weight(Some(style), default, adjustment);
    if style.font_family.is_some() {
        properties.push(family(collection, Some(style)));
    }
    if let Some(weight) = adjusted {
        properties.push(StyleProperty::FontWeight(FontWeight::new(weight)));
    } else if let Some(weight) = style.font_weight {
        properties.push(StyleProperty::FontWeight(FontWeight::new(f32::from(
            weight.value(),
        ))));
    }
    if let Some(font_style) = style.font_style {
        properties.push(StyleProperty::FontStyle(match font_style {
            FontStyle::Normal => ParleyFontStyle::Normal,
            FontStyle::Italic => ParleyFontStyle::Italic,
        }));
    }
    if let Some(size) = style.font_size {
        properties.push(StyleProperty::FontSize(size as f32));
    }
    if let Some(spacing) = style.letter_spacing {
        properties.push(StyleProperty::LetterSpacing(spacing as f32));
    }
    if let Some(spacing) = style.word_spacing {
        properties.push(StyleProperty::WordSpacing(spacing as f32));
    }
    let features = font_features(style);
    if !features.is_empty() {
        properties.push(StyleProperty::FontFeatures(FontFeatures::List(Cow::Owned(
            features,
        ))));
    }
    let variations: Vec<_> = style
        .font_variations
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
    if let Some(height) = style.height {
        properties.push(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            height as f32,
        )));
    }
}

/// The OpenType features `style` sets, as Parley takes them.
fn font_features(style: &TextStyle) -> Vec<FontFeature> {
    style
        .font_features
        .iter()
        .map(|feature| FontFeature::new(Tag::from_bytes(feature.tag.to_bytes()), feature.value))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::typography::TextStyle;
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
                default_style: None,
                font_size: 16.0,
                max_width: Some(WIDTH),
                min_width: WIDTH,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction,
                max_lines: None,
                ellipsis: None,
            })
            .expect("valid fixture shapes")
    }

    fn first_line_offset(paragraph: &ParagraphLayout) -> f32 {
        paragraph
            .shaping
            .layout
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
            !ltr.shaping.layout.is_rtl(),
            "Latin-first text under Ltr is a left-to-right paragraph"
        );
        assert!(
            rtl.shaping.layout.is_rtl(),
            "Latin-first text under Rtl is a right-to-left paragraph"
        );
        assert!(
            !shaped("\u{05E9}\u{05DC}\u{05D5}\u{05DD} abc", TextDirection::Ltr)
                .shaping
                .layout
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
            let style = TextStyle {
                font_family: Some(family.into()),
                ..TextStyle::default()
            };
            let spans: Vec<(String, Option<TextStyle>)> = vec![("Привет".to_owned(), Some(style))];
            TextContext::new(&fonts)
                .shape(&ParagraphSpec {
                    font_weight_adjustment: 0,
                    spans: &spans,
                    default_style: None,
                    font_size: 16.0,
                    max_width: None,
                    min_width: 0.0,
                    text_align: crate::typography::TextAlign::Start,
                    line_height: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    ellipsis: None,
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
                default_style: None,
                font_size: 16.0,
                max_width: Some(60.0),
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: Some(20.0),
                direction: TextDirection::Ltr,
                max_lines,
                ellipsis: None,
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
                default_style: None,
                font_size: 16.0,
                max_width: Some(96.0),
                min_width: 96.0,
                text_align: crate::typography::TextAlign::Justify,
                line_height: Some(20.0),
                direction: TextDirection::Ltr,
                max_lines: None,
                ellipsis: None,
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
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                ellipsis: None,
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
    use crate::typography::{TextAlign, TextStyle};
    use flui_foundation::TextDirection;

    use parley::Layout;

    use super::{ParagraphLayout, ParagraphSpec, SpanBrush, SpanSources};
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
            default_style: None,
            font_size: 16.0,
            max_width: Some(max_width),
            min_width: 0.0,
            text_align: TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            ellipsis: None,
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
                .shape_spans(&paragraph, paragraph.spans, SpanSources::Own)
                .expect("the fixture shapes");
            let steps_back = shaped.steps_back(&paragraph);
            shaped.layout.break_all_lines(None);
            (steps_back, shaped.steps_back(&paragraph), shaped.layout)
        };
        let space = |layout: &Layout<SpanBrush>| {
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
                        default_style: None,
                        font_size: 16.0,
                        font_weight_adjustment: 0,
                        max_width: Some(width),
                        min_width: width,
                        text_align,
                        line_height: None,
                        direction: TextDirection::Ltr,
                        max_lines,
                        ellipsis: None,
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
    /// from, shared, under any root colour, and so does one painted after
    /// the shaping is broken again at another width.
    #[test]
    fn a_painted_paragraph_shares_its_shaping_text() {
        let fonts = FontCollection::new();
        let words = spans(&["Some words ", "that wrap here"]);
        let mut ctx = TextContext::new(&fonts);
        let layout = ctx.shape(&spec(&words, 400.0)).expect("the fixture shapes");
        for root in [None, Some(crate::styling::Color::BLACK)] {
            let painted = layout.to_shaped(root);
            assert!(
                std::sync::Arc::ptr_eq(&painted.text, &layout.shaping.text),
                "{root:?}"
            );
            assert_eq!(painted.text(), "Some words that wrap here");
        }
        let text = std::sync::Arc::clone(&layout.shaping.text);
        let narrow = ctx
            .relayout(&spec(&words, 60.0), Some(layout))
            .expect("the fixture breaks again");
        assert!(narrow.metrics().line_count > 1, "the fixture wraps at 60");
        assert!(
            std::sync::Arc::ptr_eq(&narrow.shaping.text, &text),
            "breaking again keeps the text"
        );
        assert!(std::sync::Arc::ptr_eq(&narrow.to_shaped(None).text, &text));
    }

    /// A `before` shaped from other spans is shaped again, never broken
    /// again: other text, the same text split into other spans, another span
    /// count, or text an ellipsis cut.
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
                .relayout(&spec(wanted, 90.0), Some(before))
                .expect("the fixture shapes");
            assert_eq!(ctx.shaped - shaped, 1, "{other:?} is shaped again");
            assert_eq!(laid_out(&after), fresh(&fonts, &spec(wanted, 90.0)));
        }

        // A cut layout whose text and spans read like `paragraph`'s: the
        // ellipsis was shaped in the cut span's style, not in its own.
        let mut ctx = TextContext::new(&fonts);
        let one = spans(&["Some words that wrap here"]);
        let mut cut = spec(&one, 60.0);
        cut.max_lines = Some(1);
        cut.ellipsis = Some("…");
        let before = ctx.shape(&cut).expect("the fixture shapes");
        let prefix = before
            .shaping
            .text
            .strip_suffix('…')
            .expect("the fixture is cut")
            .to_owned();
        let lookalike: Spans = vec![
            (prefix, None),
            ("…".to_owned(), Some(TextStyle::new().with_font_size(30.0))),
        ];
        let after = ctx
            .relayout(&spec(&lookalike, 400.0), Some(before))
            .expect("the fixture shapes");
        assert_eq!(laid_out(&after), fresh(&fonts, &spec(&lookalike, 400.0)));

        let mut ctx = TextContext::new(&fonts);
        let mut cut = spec(&wanted, 60.0);
        cut.max_lines = Some(1);
        cut.ellipsis = Some("…");
        let before = ctx.shape(&cut).expect("the fixture shapes");
        assert!(before.ellipsized, "the fixture is cut");
        let mut wide = cut;
        wide.max_width = Some(400.0);
        let after = ctx
            .relayout(&wide, Some(before))
            .expect("the fixture shapes");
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
            .relayout(&spec(&text, 90.0), Some(held))
            .expect("the fixture shapes");
        assert_eq!(ctx.shaped, shaped);
        assert_eq!(laid_out(&after), fresh(&fonts, &spec(&text, 90.0)));
        let again = ctx.shape(&spec(&text, 300.0)).expect("the fixture shapes");
        assert_eq!(laid_out(&again), fresh(&fonts, &spec(&text, 300.0)));
    }

    /// A `before` dropped for a paragraph the context keeps leaves its
    /// buffers for the next shaping.
    #[test]
    fn a_layout_dropped_for_a_kept_paragraph_is_recycled() {
        let fonts = FontCollection::new();
        let text = spans(&["Recycled buffers"]);
        let other = spans(&["Other text"]);
        let mut ctx = TextContext::new(&fonts);
        for _ in 0..2 {
            ctx.shape(&spec(&text, 90.0)).expect("the fixture shapes");
        }
        let before = ctx.shape(&spec(&other, 300.0)).expect("the fixture shapes");
        ctx.spare_layout = None;
        let found = ctx
            .relayout(&spec(&text, 90.0), Some(before))
            .expect("the kept paragraph is found");
        drop(found);
        assert!(
            ctx.spare_layout.is_some(),
            "a kept paragraph's hit keeps the dropped buffers"
        );
    }

    #[test]
    fn ellipsis_combining_mark_clamps_cluster_ranges_to_kept_text() {
        let fonts = FontCollection::new();
        let text = spans(&["a\u{00e9}bcdefghij"]);
        let mut s = spec(&text, 24.0);
        s.max_lines = Some(1);
        // Combining acute accent merges into one cluster with the preceding character.
        s.ellipsis = Some("\u{0301}...");
        let mut ctx = TextContext::new(&fonts);
        let layout = ctx.shape(&s).expect("the fixture shapes");
        let kept = layout.kept_text;
        assert!(
            kept > 0,
            "fixture must keep at least one character before ellipsis"
        );
        for line in layout.line_layouts() {
            for run in &line.runs {
                for ch in &run.characters {
                    assert!(
                        ch.range.end <= kept,
                        "character range {:?} exceeded kept_text {}",
                        ch.range,
                        kept
                    );
                    assert!(
                        text[0].0.is_char_boundary(ch.range.start)
                            && text[0].0.is_char_boundary(ch.range.end),
                        "character range {:?} must land on UTF-8 boundaries of source text",
                        ch.range
                    );
                }
            }
        }
    }

    #[test]
    fn ellipsize_does_not_strip_previous_line_break_on_empty_last_line() {
        let fonts = FontCollection::new();
        let text = spans(&["abc\n\nhello"]);
        let mut s = spec(&text, 300.0);
        s.max_lines = Some(2);
        s.ellipsis = Some("...");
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
        huge_spec.ellipsis = Some("...");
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
