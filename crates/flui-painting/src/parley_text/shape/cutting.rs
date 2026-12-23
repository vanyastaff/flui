//! What an ellipsis makes of a paragraph's lines (ADR-0503): how many of them its box keeps, and
//! which of their text the ellipsis stands for.
//!
//! The kept lines but the last are the ones the text has in its box. The last, and every line of
//! a text that does not wrap, runs to its hard break and is cut to the box ([`fit`]). A text whose
//! lines all run so far is never broken at a width: its lines are its shaping's, and only what is
//! hidden of them changes.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;

use parley::layout::PositionedLayoutItem;
use parley::{Layout, SpanMetrics};
use smallvec::SmallVec;

use super::{
    ParagraphSpec, Shaped, ShapedSpan, SpanBrush, SpanEnds, break_above, set_one_line_box,
    trim_hard_breaks,
};
use crate::parley_text::cut::{Unit, fit, hard_lines, units_of};
use crate::parley_text::line_ends::{LineEnds, Lines, hangs, lines_reach};
use crate::parley_text::shape_cache::KeptShaping;
use crate::parley_text::stable_widths::{all_fit, steps_back_by};
use crate::typography::{TextOverflow, TextStyle};

/// How far a text may stand past its box and be in it, in logical pixels: a box as
/// high as its parent worked out for three lines holds three.
pub(super) const PAST_THE_BOX: f64 = 0.01;

/// What cuts the lines of a paragraph, and how it does in the box the paragraph is laid out in.
#[derive(Clone)]
pub(in crate::parley_text) struct Cutting {
    overflow: TextOverflow,
    /// The greatest height of the box, where the paragraph [reads one](Self::reads_height).
    max_height: Option<f32>,
    reads_height: bool,
    /// `…` in the paragraph's own style.
    pub(super) ellipsis: Arc<KeptShaping>,
    pub(super) ellipsis_width: f32,
    /// The text's units, where all its lines end at hard breaks alone.
    units: Option<Arc<[Unit]>>,
    /// The box each style of the shaping gives its line, by the style's index, the root's first;
    /// `None` where they are one.
    boxes: Option<Arc<[LineBox]>>,
    /// The kept lines that run to their hard breaks: the last ones.
    pub(super) lines: SmallVec<[CutLine; 1]>,
    /// How far back the clusters of a line move the pen at most, all of them together, where letters
    /// are set closer than they are wide.
    pub(super) back: f32,
    /// Whether the lines were cut again since the paragraph was laid out, so that what its
    /// shaping was painted as is not what it shows.
    pub(super) recut: bool,
}

/// A kept line that runs to its hard break, as its box shows it.
#[derive(Clone, Debug)]
pub(in crate::parley_text) struct CutLine {
    /// What an ellipsis stands for; `None` where the line is shown whole.
    pub(super) hidden: Option<Hidden>,
    /// How wide what is shown is, the ellipsis included.
    pub(super) shown: f32,
    /// How far the white space that ends the line hangs past it.
    pub(super) hang: f32,
    /// The box of what is shown, where the line is cut and its text has several.
    pub(super) line_box: Option<LineBox>,
}

/// The text an ellipsis stands for.
#[derive(Clone, Debug)]
pub(super) struct Hidden {
    pub(super) bytes: Range<usize>,
    /// The first byte of the cluster whose place the ellipsis takes: the hidden one next to what
    /// is kept.
    pub(super) at: usize,
    /// The byte of the carriage return behind them, of the break that ends the line. It is no
    /// part of what the ellipsis stands for, and Parley sets it as wide as a space.
    pub(super) carriage_return: Option<usize>,
}

/// How far a line's box reaches from its baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineBox {
    pub(super) over: f32,
    pub(super) under: f32,
}

impl LineBox {
    /// The box of a span whose font has `metrics`, in lines `height` tall, as Parley makes it.
    fn of(metrics: SpanMetrics, height: f32) -> Self {
        let leading = height - (metrics.ascent + metrics.descent);
        let over = metrics.ascent + leading / 2.0;
        Self {
            over,
            under: height - over,
        }
    }

    pub(super) fn height(self) -> f32 {
        self.over + self.under
    }

    /// The box that holds both.
    fn around(self, other: Self) -> Self {
        Self {
            over: self.over.max(other.over),
            under: self.under.max(other.under),
        }
    }
}

impl Cutting {
    /// What cuts `paragraph`, shaped as `shaped` with no line wrapped, beside `ellipsis`, which
    /// is `ellipsis_width` wide.
    pub(super) fn new(
        paragraph: &ParagraphSpec<'_>,
        shaped: &Shaped,
        ellipsis: Arc<KeptShaping>,
        ellipsis_width: f32,
    ) -> Self {
        let (layout, text) = (&shaped.layout, &shaped.text);
        let hard = paragraph.ends_lines_at_breaks_alone();
        Self {
            overflow: paragraph.overflow,
            max_height: None,
            reads_height: paragraph.reads_height(),
            ellipsis,
            ellipsis_width,
            units: hard.then(|| {
                let mut units = Vec::with_capacity(text.len());
                for line in layout.lines() {
                    units_of(&line, text, &mut units);
                }
                units.into()
            }),
            boxes: line_boxes(paragraph, layout, &shaped.spans),
            lines: SmallVec::new(),
            back: if hard {
                steps_back_by(layout.lines())
            } else {
                0.0
            },
            recut: false,
        }
    }

    /// Whether every line ends at a hard break, so that the shaping's own lines are the paragraph's
    /// in every box.
    pub(super) fn is_hard(&self) -> bool {
        self.units.is_some()
    }

    /// Takes the greatest height of the next box, and whether that is another one.
    pub(super) fn set_height(&mut self, max_height: Option<f32>) -> bool {
        let max_height = max_height.filter(|height| self.reads_height && height.is_finite());
        let changed = max_height != self.max_height;
        self.max_height = max_height;
        changed
    }

    /// Takes the greatest height of the next box. Whether it keeps the lines the one before did:
    /// `height` tall together, and `truncated` where they do not show all of the text.
    pub(super) fn move_to_height(
        &mut self,
        max_height: Option<f32>,
        layout: &Layout<SpanBrush>,
        max_lines: Option<NonZeroUsize>,
        height: f32,
        truncated: bool,
    ) -> bool {
        let before = self.line_limit(layout, max_lines);
        if !self.set_height(max_height) {
            return true;
        }
        if truncated {
            self.boxes.is_none() && self.line_limit(layout, max_lines) == before
        } else {
            self.max_height
                .is_none_or(|most| f64::from(height) <= f64::from(most) + PAST_THE_BOX)
        }
    }

    /// Whether an ellipsis stands for some of the text.
    pub(super) fn hides(&self) -> bool {
        self.lines.iter().any(|line| line.hidden.is_some())
    }

    /// The bytes held beside the paragraph's own shaping.
    pub(in crate::parley_text) fn held_bytes(&self) -> usize {
        size_of::<Self>()
            + self.units.as_deref().map_or(0, size_of_val)
            + self.boxes.as_deref().map_or(0, size_of_val)
    }

    /// The lines of `text`, laid out as `layout`, that a box `width` wide keeps, where all of them
    /// end at hard breaks alone; `None` for another text.
    pub(super) fn cut_hard_lines(
        &mut self,
        layout: &Layout<SpanBrush>,
        text: &str,
        width: f32,
        max_lines: Option<NonZeroUsize>,
    ) -> Option<Lines> {
        let units = self.units.clone()?;
        let mut limit = self.line_limit(layout, max_lines);
        let mut lines = Lines::NONE;
        loop {
            self.lines.clear();
            let (mut at, mut hard) = (0, hard_lines(&units));
            for line in hard.by_ref().take(limit) {
                at += line.len();
                let end = units.get(at).map_or(text.len(), Unit::start);
                let below = lines.kept + 1 == limit && goes_on(text, end);
                self.keep(line, text, end, width, below, &mut lines);
            }
            lines.total += usize::from(hard.next().is_some());
            let Some(fewer) = self.fewer(layout, lines.kept) else {
                return Some(lines);
            };
            limit = fewer;
            // As few are kept at the widths that cut the lines of every try as this one does.
            lines = Lines {
                fits: lines.fits,
                longer: lines.longer,
                ..Lines::NONE
            };
        }
    }

    /// Breaks `layout`, a layout of `text`, into the lines a box `width` wide keeps.
    pub(super) fn break_lines(
        &mut self,
        layout: &mut Layout<SpanBrush>,
        text: &str,
        width: f32,
        max_lines: Option<NonZeroUsize>,
        justified: bool,
    ) -> Lines {
        let mut units = Vec::new();
        let mut limit = self.line_limit(layout, max_lines);
        loop {
            break_above(layout, width, limit - 1, None);
            let mut lines = Lines::NONE;
            self.lines.clear();
            // A text that ends before the last line it may have is shown whole.
            let above = layout.len().min(limit - 1);
            let reach = lines_reach(layout, text, above, width, justified);
            lines.reach = reach.width;
            lines.hang = layout
                .lines()
                .take(above)
                .map(|line| line.metrics().hanging_advance)
                .fold(0.0, f32::max);
            (lines.kept, lines.total) = (above, above);
            if let Some(line) = layout.get(above) {
                let end = line.text_range().end;
                units.clear();
                units_of(&line, text, &mut units);
                let below = above + 1 < layout.len() && goes_on(text, end);
                self.keep(&units, text, end, width, below, &mut lines);
            }
            lines.total = layout.len();
            lines.fits = width;
            // A wider box changes nothing where every line ends hard, fits and is kept whole.
            let whole = !reach.of_box && lines.total == lines.kept && !self.hides();
            if !(whole && all_fit(layout, width)) {
                lines.longer = width;
            }
            let Some(fewer) = self.fewer(layout, lines.kept) else {
                self.back = steps_back_by(layout.lines().take(lines.kept));
                return lines;
            };
            limit = fewer;
        }
    }

    /// The lines of `text` a box `width` wide keeps, those above the last added up from `ends`;
    /// `None` where sums do not tell them.
    pub(super) fn count_lines(
        &mut self,
        ends: &LineEnds,
        layout: &Layout<SpanBrush>,
        text: &str,
        width: f32,
        max_lines: Option<NonZeroUsize>,
    ) -> Option<Lines> {
        if self.boxes.is_some() {
            return None;
        }
        let limit = self.line_limit(layout, max_lines);
        let (mut lines, rest) = ends.lines_above(width, limit - 1)?;
        // No cluster of such a text does.
        self.back = 0.0;
        self.lines.clear();
        if let Some(rest) = rest {
            let line = hard_lines(rest).next().unwrap_or(&[]);
            let end = rest.get(line.len()).map_or(text.len(), Unit::start);
            self.keep(line, text, end, width, goes_on(text, end), &mut lines);
            lines.total += usize::from(line.last().is_some_and(Unit::is_break));
        }
        Some(lines)
    }

    /// Adds `line`, which ends at byte `end` of `text`, to the kept lines, cut to a box `width`
    /// wide; text `below` it that is left out is hidden with its end.
    fn keep(
        &mut self,
        line: &[Unit],
        text: &str,
        end: usize,
        width: f32,
        below: bool,
        lines: &mut Lines,
    ) {
        let fitted = fit(line, width, self.ellipsis_width, self.overflow, below);
        // Of the line without its hard break.
        let length = line.len() - usize::from(line.last().is_some_and(Unit::is_break));
        let byte = |unit: usize| line.get(unit).map_or(end, Unit::start);
        let hidden = fitted.hidden.as_ref().map(|units| {
            let to = if below { text.len() } else { byte(units.end) };
            let to_break = before_carriage_return(text, to);
            Hidden {
                bytes: byte(units.start)..to_break,
                at: byte(if units.start == 0 && units.end < length {
                    units.end - 1
                } else {
                    units.start
                }),
                carriage_return: (to_break < to).then_some(to_break),
            }
        });
        let line_box = fitted
            .hidden
            .and_then(|units| Some((units, self.boxes.as_deref()?)))
            .map(|(units, boxes)| {
                let shown = line[..units.start].iter().chain(&line[units.end..length]);
                shown
                    .filter_map(|unit| boxes.get(usize::from(unit.style())))
                    .fold(boxes[0], |around, unit| around.around(*unit))
            });
        lines.kept += 1;
        lines.total += 1;
        lines.reach = lines.reach.max(fitted.shown);
        lines.hang = lines.hang.max(fitted.hang);
        lines.text_end = if below { text.len() } else { end };
        lines.fits = lines.fits.max(fitted.least);
        lines.longer = lines.longer.min(fitted.more);
        self.lines.push(CutLine {
            hidden,
            shown: fitted.shown,
            hang: fitted.hang,
            line_box,
        });
    }

    /// How many lines are kept at most: as many as `max_lines` allows and, where all have the box
    /// of the first one of `layout`, as end within the height.
    fn line_limit(&self, layout: &Layout<SpanBrush>, max_lines: Option<NonZeroUsize>) -> usize {
        let limit = max_lines.map_or(usize::MAX, NonZeroUsize::get);
        let line_height = layout.get(0).map_or(0.0, |line| line.metrics().line_height);
        match self.max_height {
            Some(height) if self.boxes.is_none() && line_height > 0.0 => {
                let within = (f64::from(height) + PAST_THE_BOX) / f64::from(line_height);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the whole lines a height holds; a negative one holds none"
                )]
                let within = within as usize;
                limit.min(within.max(1))
            }
            _ => limit,
        }
    }

    /// How many lines to try where the `count` kept ones end past the height; `None` where they
    /// do not, or where only one is left.
    ///
    /// The lines that end within it stay as they are, and the one after them may be lower once it
    /// is the last: what makes it high may be what its ellipsis hides.
    fn fewer(&self, layout: &Layout<SpanBrush>, count: usize) -> Option<usize> {
        let (height, boxes) = (self.max_height?, self.boxes.as_deref()?);
        let height = f64::from(height) + PAST_THE_BOX;
        let (mut within, mut bottom) = (0, 0.0);
        for line in super::shown::standing(layout, count, &self.lines) {
            let below = bottom + f64::from(line.height);
            if below > height {
                break;
            }
            bottom = below;
            within += 1;
        }
        if within == count || count == 1 {
            return None;
        }
        let may_be_lower = within + 1 < count && bottom + f64::from(boxes[0].height()) <= height;
        Some(if may_be_lower {
            within + 1
        } else {
            within.max(1)
        })
    }

    /// Where the text of the kept `lines` ends for a reader: with it all where the ellipsis stands
    /// for the rest, or without the hard breaks after which lines were left out.
    pub(super) fn kept_text(&self, text: &str, lines: &Lines) -> usize {
        let hidden = self.lines.last().and_then(|line| line.hidden.as_ref());
        if lines.total > lines.kept && hidden.is_none_or(|hidden| hidden.bytes.end < text.len()) {
            trim_hard_breaks(text, lines.text_end)
        } else {
            text.len()
        }
    }
}

/// Whether there is text a reader would miss after byte `end` of `text`: more than white space.
fn goes_on(text: &str, end: usize) -> bool {
    text.get(end..)
        .is_some_and(|below| below.chars().any(|c| !hangs(c)))
}

/// `end`, or the byte before the carriage return that breaks the line with a line feed there: no
/// caret stands between the two.
fn before_carriage_return(text: &str, end: usize) -> usize {
    match text.as_bytes().get(end.wrapping_sub(1)..=end) {
        Some(b"\r\n") => end - 1,
        _ => end,
    }
}

/// The box each style of `layout`, the layout of `paragraph`'s `spans`, gives its line, by its
/// index; `None` where every line has the root's. A break alone in its style has the root's box here
/// and its own in `layout`: what a cut line shows holds no break.
fn line_boxes(
    paragraph: &ParagraphSpec<'_>,
    layout: &Layout<SpanBrush>,
    spans: &[ShapedSpan],
) -> Option<Arc<[LineBox]>> {
    if spans.len() < 2 {
        return None;
    }
    let height = |span: Option<usize>| {
        let style = span.and_then(|span| paragraph.spans.get(span)?.1.as_ref());
        line_height(paragraph, style)
    };
    // The root takes the box of the first text (`shape_spans`).
    let first = spans.iter().position(|span| span.len > 0);
    let root = LineBox::of(layout.root_span_metrics()?, height(first));
    let ends = SpanEnds::of(spans);
    let mut boxes = vec![root; layout.styles().len()];
    // A run of glyphs is of one style, and each of its clusters says of which span.
    let mut span_of: Vec<Option<usize>> = vec![None; boxes.len()];
    for run in layout.lines().flat_map(|line| line.runs()) {
        for cluster in run.clusters() {
            if let Some(span @ None) = span_of.get_mut(usize::from(cluster.style_index())) {
                *span = ends.at(cluster.text_range().start);
            }
        }
    }
    for item in layout.lines().flat_map(|line| line.items()) {
        let PositionedLayoutItem::GlyphRun(run) = item else {
            continue;
        };
        let style = usize::from(run.style_index());
        if let (Some(of_style), Some(span)) = (boxes.get_mut(style), span_of.get(style)) {
            *of_style = LineBox::of(run.span_metrics(), height(*span));
        }
    }
    let of_root = |of_style: &LineBox| *of_style == root;
    let one = set_one_line_box(paragraph) && boxes.iter().all(of_root);
    (!one).then(|| boxes.into())
}

/// How tall the lines are that a span of `paragraph` styled `style` makes, as `shape_spans` has
/// Parley set them.
#[expect(
    clippy::cast_possible_truncation,
    reason = "f64 style values narrow to Parley's f32 layout space"
)]
fn line_height(paragraph: &ParagraphSpec<'_>, style: Option<&TextStyle>) -> f32 {
    let own = |of: fn(&TextStyle) -> Option<f64>| {
        let default = || paragraph.default_style.and_then(of);
        style
            .and_then(of)
            .or_else(default)
            .map(|value| value as f32)
    };
    let size = own(|style| style.font_size).unwrap_or(paragraph.font_size);
    own(|style| style.height).map_or_else(
        || paragraph.line_height.unwrap_or(size * 1.2),
        |height| height * size,
    )
}
