//! Carets, selection boxes, hit-testing, line metrics and word boundaries on
//! the [`ParagraphLayout`] that measured and painted (flui-painting
//! `ARCHITECTURE.md`, mapping decision 15).
//!
//! Every answer is in the painted box's coordinates: cluster edges use
//! Parley's aligned line offsets and advances, just as painted glyphs do. A caret in the text an
//! ellipsis stands for sits in the ellipsis. Only the kept text is reachable: an offset past it, in
//! dropped lines, answers its end.

use std::ops::Range;
use std::sync::OnceLock;

use flui_foundation::geometry::{Offset, Rect};
use parley::layout::BreakReason;

use super::ParagraphLayout;
use super::shape::Shows;
use crate::text_boundaries::{grapheme_bounds, graphemes, is_line_break, word_at};
use crate::typography::{
    LineMetrics, LineSide, TextAffinity, TextBox, TextCharacter, TextLineBounds, TextLineLayout,
    TextLineRun, TextPosition, TextRange,
};
use flui_foundation::TextDirection;

/// One cluster where it is painted.
#[derive(Clone, Debug)]
pub(super) struct PlacedCluster {
    range: Range<usize>,
    left: f32,
    right: f32,
    rtl: bool,
    hard_break: bool,
    /// How much of its right end is a hyphen that stands past its letter.
    hyphen: f32,
}

impl PlacedCluster {
    /// The x of the edge a caret before the cluster sits on.
    fn leading(&self) -> f32 {
        if self.rtl { self.right } else { self.left }
    }

    /// The x of the edge a caret after the cluster sits on.
    fn trailing(&self) -> f32 {
        if self.rtl { self.left } else { self.right }
    }

    /// The x at byte `offset` inside the cluster, in proportion to the bytes
    /// before it.
    #[expect(
        clippy::cast_precision_loss,
        reason = "byte counts within one cluster are tiny"
    )]
    fn x_at(&self, offset: usize) -> f32 {
        let len = self.range.len().max(1) as f32;
        let progress = offset.saturating_sub(self.range.start) as f32 / len;
        let width = self.right - self.left - self.hyphen;
        if self.rtl {
            self.right - width * progress
        } else {
            self.left + width * progress
        }
    }

    fn direction(&self) -> TextDirection {
        direction_of(self.rtl)
    }
}

fn direction_of(rtl: bool) -> TextDirection {
    if rtl {
        TextDirection::Rtl
    } else {
        TextDirection::Ltr
    }
}

/// Where a caret stands: its line and x, and which clusters of the line are on its sides.
struct CaretPlace {
    line: usize,
    x: f32,
    among: Among,
}

/// A caret's place among the clusters of its line, counted from the left.
#[derive(Clone, Copy)]
enum Among {
    /// Between two of them: as many are on its left.
    Between(usize),
    /// Inside one.
    Inside(usize),
}

impl CaretPlace {
    /// At the start of line `line`, where no cluster is beside the caret.
    fn at_start(lines: &[PlacedLine], line: usize) -> Self {
        Self {
            line,
            x: lines.get(line).map_or(0.0, |line| line.start),
            among: Among::Between(0),
        }
    }
}

/// What is painted on one side of a caret.
#[derive(Debug)]
pub(crate) struct Beside {
    /// The line the caret is painted on.
    pub(crate) line: usize,
    /// The text there; `None` at that end of the line.
    pub(crate) run: Option<RunBeside>,
}

/// A stretch of one direction on one side of a caret, from the caret on.
#[derive(Debug)]
pub(crate) struct RunBeside {
    pub(crate) text: Range<usize>,
    pub(crate) direction: TextDirection,
    /// Whether nothing is painted past it on the line.
    pub(crate) ends_line: bool,
}

impl LineView<'_> {
    /// The caret before cluster `at`, on line `line`.
    fn leading(&self, line: usize, at: usize) -> CaretPlace {
        let cluster = &self.clusters[at];
        CaretPlace {
            line,
            x: cluster.leading(),
            among: Among::Between(at + usize::from(cluster.rtl)),
        }
    }

    /// The caret after cluster `at`, on line `line`.
    fn trailing(&self, line: usize, at: usize) -> CaretPlace {
        let cluster = &self.clusters[at];
        CaretPlace {
            line,
            x: cluster.trailing(),
            among: Among::Between(at + usize::from(!cluster.rtl)),
        }
    }

    /// The caret at byte `offset` inside cluster `at`, on line `line`.
    fn inside(&self, line: usize, at: usize, offset: usize) -> CaretPlace {
        CaretPlace {
            line,
            x: self.clusters[at].x_at(offset),
            among: Among::Inside(at),
        }
    }

    /// Where a caret stands at the `side` end of what the line shows of `range`: at the outermost
    /// cluster of it, on that side of its text.
    fn edge(&self, range: &Range<usize>, side: LineSide) -> Option<TextPosition> {
        let end = range.end.min(self.line.text_end);
        let mut shown = (self.clusters.iter())
            .filter(|cluster| cluster.range.start < end && range.start < cluster.range.end);
        let cluster = match side {
            LineSide::Left => shown.next()?,
            LineSide::Right => shown.next_back()?,
        };
        Some(if (side == LineSide::Left) == cluster.rtl {
            TextPosition::upstream(cluster.range.end.min(end))
        } else {
            TextPosition::downstream(cluster.range.start.max(range.start))
        })
    }

    /// The stretch of one direction on `side` of a caret that stands `among` the clusters, at
    /// byte `offset` where that is inside one. A hard break paints nothing and is in no stretch.
    fn run_beside(&self, among: Among, offset: usize, side: LineSide) -> Option<RunBeside> {
        let (left, right) = match among {
            Among::Between(at) => self.clusters.split_at(at),
            Among::Inside(at) => (&self.clusters[..=at], &self.clusters[at..]),
        };
        let shown = |cluster: &&PlacedCluster| cluster.range.start < self.line.text_end;
        match side {
            LineSide::Left => run_of(left.iter().rev().filter(shown), among, offset, side),
            LineSide::Right => run_of(right.iter().filter(shown), among, offset, side),
        }
    }
}

/// The first stretch of one direction of `clusters`, which go away from a caret to `side`.
fn run_of<'a>(
    clusters: impl Iterator<Item = &'a PlacedCluster>,
    among: Among,
    offset: usize,
    side: LineSide,
) -> Option<RunBeside> {
    let mut clusters = clusters.peekable();
    let first = clusters.next()?;
    // Whether the text goes on that way, or back.
    let onward = (side == LineSide::Right) != first.rtl;
    let mut text = first.range.clone();
    if matches!(among, Among::Inside(_)) {
        if onward {
            text.start = offset;
        } else {
            text.end = offset;
        }
    }
    while let Some(next) = clusters.next_if(|next| {
        next.rtl == first.rtl
            && if onward {
                next.range.start == text.end
            } else {
                next.range.end == text.start
            }
    }) {
        if onward {
            text.end = next.range.end;
        } else {
            text.start = next.range.start;
        }
    }
    Some(RunBeside {
        text,
        direction: first.direction(),
        ends_line: clusters.peek().is_none(),
    })
}

/// One kept line where it is painted.
#[derive(Debug)]
pub(super) struct PlacedLine {
    top: f32,
    bottom: f32,
    /// Where a caret on the line with no cluster sits.
    start: f32,
    /// Where the line's text starts.
    text_start: usize,
    /// Where the line's text ends, its hard break left out.
    text_end: usize,
    /// Its kept clusters among [`PlacedLines::clusters`], in visual order.
    clusters: Range<usize>,
    /// True when `clusters` is already sorted and non-overlapping in logical
    /// text order, allowing binary search in [`ParagraphLayout::caret_at`].
    logical_order: bool,
    /// True when `clusters` has non-decreasing `right` edges, allowing binary
    /// search in [`ParagraphLayout::position_at`].
    monotonic_x: bool,
}

/// The kept lines, and what was asked of them.
#[derive(Debug)]
pub(super) struct PlacedLines {
    lines: Vec<PlacedLine>,
    /// The clusters of every line, each line's after those of the one above.
    clusters: Vec<PlacedCluster>,
    /// The lines by run and grapheme, for `TextPainter::line_layouts`; built on the first query.
    layouts: OnceLock<Vec<TextLineLayout>>,
}

/// A placed line and its clusters.
#[derive(Clone, Copy)]
struct LineView<'a> {
    line: &'a PlacedLine,
    clusters: &'a [PlacedCluster],
}

impl PlacedLines {
    fn get(&self, index: usize) -> Option<LineView<'_>> {
        self.lines.get(index).map(|line| self.view(line))
    }

    fn view<'a>(&'a self, line: &'a PlacedLine) -> LineView<'a> {
        LineView {
            line,
            clusters: &self.clusters[line.clusters.clone()],
        }
    }

    fn views(&self, lines: Range<usize>) -> impl Iterator<Item = LineView<'_>> {
        self.lines[lines].iter().map(|line| self.view(line))
    }
}

impl ParagraphLayout {
    /// The kept lines, placed on the first query and kept with the layout.
    fn placed(&self) -> &PlacedLines {
        self.placed.get_or_init(|| Box::new(self.place_lines()))
    }

    /// Places what the kept lines show where paint puts it: their clusters, and an ellipsis over
    /// the text it stands for.
    fn place_lines(&self) -> PlacedLines {
        let mut lines = Vec::with_capacity(self.kept());
        // No cluster shows less than a byte.
        let mut clusters = Vec::with_capacity(self.kept_text);
        for line in self.shown_lines() {
            let first = clusters.len();
            for piece in line.pieces() {
                let (range, hard_break) = match piece.shows {
                    Shows::Cluster(cluster) => (cluster.text_range(), cluster.is_hard_line_break()),
                    Shows::Ellipsis(hidden) => (hidden.clone(), false),
                };
                if range.start < self.kept_text {
                    clusters.push(PlacedCluster {
                        range,
                        left: piece.left,
                        right: piece.right,
                        rtl: piece.rtl,
                        hard_break,
                        hyphen: piece.hyphen,
                    });
                }
            }
            let logical_order = clusters[first..]
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start);
            let monotonic_x = clusters[first..]
                .windows(2)
                .all(|pair| pair[0].right <= pair[1].right);
            let text = line.text_range(self.kept_text);
            lines.push(PlacedLine {
                top: line.top,
                bottom: line.bottom,
                start: line.start,
                text_start: text.start,
                text_end: text.start
                    + self.shaping.text[text]
                        .trim_end_matches(is_line_break)
                        .len(),
                clusters: first..clusters.len(),
                logical_order,
                monotonic_x,
            });
        }
        clusters.shrink_to_fit();
        PlacedLines {
            lines,
            clusters,
            layouts: OnceLock::new(),
        }
    }

    /// The text the lines show, as far as they are kept.
    pub(crate) fn text(&self) -> &str {
        &self.shaping.text[..self.kept_text]
    }

    /// `offset` clamped to the kept text and snapped down to a char boundary.
    fn clamp_offset(&self, offset: usize) -> usize {
        self.shaping
            .text
            .floor_char_boundary(offset.min(self.kept_text))
    }

    /// Where the caret before the text at `offset` stands.
    ///
    /// Inside a cluster that spans several scalars the caret is a proportional
    /// slice of it. Where the clusters before and after `offset` are painted
    /// apart (a soft wrap, a bidi run boundary), `Downstream` takes the edge
    /// of the one after and `Upstream` the edge of the one before; after a hard
    /// break the caret starts the next line whatever the affinity.
    fn caret_place(&self, placed: &PlacedLines, position: TextPosition) -> CaretPlace {
        let offset = self.clamp_offset(position.offset);
        let lines = &placed.lines;
        // The line and the place in it of the cluster that ends at `offset`, and of the one that
        // starts there.
        let mut before: Option<(usize, usize)> = None;
        let mut after: Option<(usize, usize)> = None;
        let hi = lines.partition_point(|line| line.text_start <= offset);
        let lo = lines[..hi]
            .partition_point(|line| line.text_start < offset)
            .saturating_sub(1);
        for (index, line) in (lo..hi).zip(placed.views(lo..hi)) {
            if line.line.logical_order {
                let pivot = line.clusters.partition_point(|c| c.range.end <= offset);
                let mut prev = pivot;
                while prev > 0 && line.clusters[prev - 1].range.end == offset {
                    prev -= 1;
                }
                for (at, cluster) in line.clusters.iter().enumerate().take(pivot).skip(prev) {
                    before = Some((index, at));
                    if cluster.range.start == offset {
                        after = Some((index, at));
                    }
                }
                if let Some(cluster) = line.clusters.get(pivot) {
                    if cluster.range.start < offset && offset < cluster.range.end {
                        return line.inside(index, pivot, offset);
                    }
                    if cluster.range.start == offset {
                        after = Some((index, pivot));
                    }
                }
            } else {
                for (at, cluster) in line.clusters.iter().enumerate() {
                    if cluster.range.start < offset && offset < cluster.range.end {
                        return line.inside(index, at, offset);
                    }
                    if cluster.range.end == offset {
                        before = Some((index, at));
                    }
                    if cluster.range.start == offset {
                        after = Some((index, at));
                    }
                }
            }
        }
        let leading = |(line, at): (usize, usize)| placed.view(&lines[line]).leading(line, at);
        let trailing = |(line, at): (usize, usize)| placed.view(&lines[line]).trailing(line, at);
        match (before, after) {
            (Some((line, at)), after) if placed.view(&lines[line]).clusters[at].hard_break => after
                .map_or_else(
                    || {
                        // Nothing follows the break: the caret is on the last line, or
                        // past it on the one left out of the paragraph.
                        let whole = self.keeps_every_line();
                        let next = lines.len() - usize::from(whole);
                        CaretPlace::at_start(lines, next)
                    },
                    leading,
                ),
            (Some(before), _) if position.affinity == TextAffinity::Upstream => trailing(before),
            (_, Some(after)) => leading(after),
            (Some(before), None) => trailing(before),
            (None, None) => {
                let line = lines
                    .iter()
                    .rposition(|line| line.text_start <= offset)
                    .unwrap_or(0);
                CaretPlace::at_start(lines, line)
            }
        }
    }

    /// The x of the caret at `position` and the index of its line.
    fn caret_at(&self, placed: &PlacedLines, position: TextPosition) -> (f32, usize) {
        let place = self.caret_place(placed, position);
        (place.x, place.line)
    }

    /// The text painted on `side` of the caret at `position`, and the line it is on.
    pub(crate) fn beside(&self, position: TextPosition, side: LineSide) -> Beside {
        let place = self.caret_place(self.placed(), position);
        let run = self.placed().get(place.line).and_then(|line| {
            line.run_beside(place.among, self.clamp_offset(position.offset), side)
        });
        Beside {
            line: place.line,
            run,
        }
    }

    /// Where a caret stands at the `side` end of line `index`; `None` for a line that shows no
    /// text, or past the last kept one.
    pub(crate) fn line_edge(&self, index: usize, side: LineSide) -> Option<TextPosition> {
        let line = self.placed().get(index)?;
        line.edge(&(line.line.text_start..line.line.text_end), side)
    }

    /// Where a caret stands at the `side` end of what is painted of `range`; `None` for a range
    /// over several lines, over a line break or over nothing painted.
    pub(crate) fn painted_edge(&self, range: Range<usize>, side: LineSide) -> Option<TextPosition> {
        let placed = self.placed();
        let first = (placed.lines).partition_point(|line| line.text_start <= range.start);
        let line = placed.get(first.checked_sub(1)?)?;
        (!range.is_empty() && range.end <= line.line.text_end)
            .then(|| line.edge(&range, side))
            .flatten()
    }

    /// The top-left of the caret before the text at `position`, in the
    /// painted box. Per scalar: an offset inside a grapheme gets its own
    /// caret, a proportional slice of the cluster.
    pub(crate) fn caret(&self, position: TextPosition) -> Offset<f64> {
        let placed = self.placed();
        let (x, line) = self.caret_at(placed, position);
        let top = placed.lines.get(line).map_or(0.0, |line| line.top);
        Offset::new(f64::from(x), f64::from(top))
    }

    /// The line the caret at `position` is painted on.
    pub(crate) fn line_of(&self, position: TextPosition) -> usize {
        self.caret_at(self.placed(), position).1
    }

    /// The way the paragraph of line `index` reads, where all its words and numbers read one way,
    /// each after the other; `None` where they turn, and for a paragraph without any.
    pub(crate) fn paragraph_reading(&self, index: usize) -> Option<TextDirection> {
        let placed = self.placed();
        let lines = &placed.lines;
        // U+2028 ends a line and no paragraph, for the shaper and for UAX #9 alike.
        let wraps = |pair: &[PlacedLine]| {
            let between = pair[0].text_end..pair[1].text_start;
            matches!(&self.shaping.text[between], "" | "\u{2028}")
        };
        let above = lines.get(..=index)?;
        let start = index
            - above
                .windows(2)
                .rev()
                .take_while(|pair| wraps(pair))
                .count();
        let end = index
            + lines[index..]
                .windows(2)
                .take_while(|pair| wraps(pair))
                .count();
        let mut reading = None;
        for line in placed.views(start..end + 1) {
            let mut last: Option<&PlacedCluster> = None;
            for next in line.clusters.iter().filter(|cluster| {
                let text = self.shaping.text.get(cluster.range.clone());
                text.is_some_and(|text| text.contains(char::is_alphanumeric))
            }) {
                let follows = last.is_none_or(|last| {
                    if next.rtl {
                        next.range.end <= last.range.start
                    } else {
                        last.range.end <= next.range.start
                    }
                });
                if !follows || *reading.get_or_insert(next.rtl) != next.rtl {
                    return None;
                }
                last = Some(next);
            }
        }
        reading.map(direction_of)
    }

    /// Where line `index` is and which text it holds, `None` past the last
    /// kept line.
    pub(crate) fn line_bounds(&self, index: usize) -> Option<TextLineBounds> {
        self.placed().lines.get(index).map(|line| TextLineBounds {
            top: f64::from(line.top),
            bottom: f64::from(line.bottom),
            text: line.text_start..line.text_end,
        })
    }

    /// The kept lines whose boxes reach into `top..bottom` of the painted box.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a height in layout space narrows to Parley's f32"
    )]
    pub(crate) fn lines_between(&self, top: f64, bottom: f64) -> Range<usize> {
        let lines = &self.placed().lines;
        let first = lines.partition_point(|line| line.bottom <= top as f32);
        let end = lines.partition_point(|line| line.top < bottom as f32);
        first..end.max(first)
    }

    /// The text position nearest `point`, in the painted box, snapped to a
    /// grapheme boundary.
    ///
    /// Above the first line reads as the first line and below the last as
    /// the last. The cluster under the point answers the edge the point is
    /// nearer; a hit past a hard break's cluster answers its start, since the
    /// position after it is on the next line. An offset inside a grapheme
    /// goes to whichever of the grapheme's edges has its caret nearer the
    /// point on the same line.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a point in layout space narrows to Parley's f32"
    )]
    pub(crate) fn position_at(&self, point: Offset<f64>) -> TextPosition {
        let placed = self.placed();
        let (x, y) = (point.dx as f32, point.dy as f32);
        // The first line that ends below the point, or else the last: the last too where the point is
        // at no height.
        let above = (placed.lines).partition_point(|line| y >= line.bottom || y.is_nan());
        let index = above.min(placed.lines.len().saturating_sub(1));
        let Some(line) = placed.get(index) else {
            return TextPosition::downstream(0);
        };
        let found = if line.line.monotonic_x {
            let at = line
                .clusters
                .partition_point(|cluster| x >= cluster.right || x.is_nan());
            line.clusters.get(at)
        } else {
            line.clusters.iter().find(|cluster| x < cluster.right)
        };
        let Some(cluster) = found.or(line.clusters.last()) else {
            return TextPosition::downstream(line.line.text_start);
        };
        let left_half = x <= f32::midpoint(cluster.left, cluster.right - cluster.hyphen);
        let (offset, affinity) = if cluster.hard_break || left_half != cluster.rtl {
            (cluster.range.start, TextAffinity::Downstream)
        } else {
            (cluster.range.end, TextAffinity::Upstream)
        };
        let offset = self.clamp_offset(offset);
        let (start, end) = grapheme_bounds(&self.shaping.text[..self.kept_text], offset);
        if start == end {
            return TextPosition::new(offset, affinity);
        }
        let candidate = |offset: usize, affinity: TextAffinity| {
            let position = TextPosition::new(offset, affinity);
            let (caret, on) = self.caret_at(placed, position);
            (on == index).then_some(((caret - x).abs(), position))
        };
        match (
            candidate(start, TextAffinity::Downstream),
            candidate(end, TextAffinity::Upstream),
        ) {
            (Some((to_start, at_start)), Some((to_end, at_end))) => {
                if to_end < to_start {
                    at_end
                } else {
                    at_start
                }
            }
            (None, Some((_, at_end))) => at_end,
            (Some((_, at_start)), None) => at_start,
            (None, None) => TextPosition::downstream(start),
        }
    }

    /// The boxes of the text in `range`: one per stretch of adjacent
    /// clusters of one direction on one line, in visual order, as tall as the
    /// line box. A hard break paints nothing and gets no box.
    pub(crate) fn boxes(&self, range: TextRange) -> Vec<TextBox> {
        let end = self.clamp_offset(range.end);
        let start = self.clamp_offset(range.start.min(end));
        if start >= end {
            return Vec::new();
        }
        let mut boxes = Vec::new();
        let placed = self.placed();
        let lines = &placed.lines;
        let first = lines
            .partition_point(|line| line.text_start <= start)
            .saturating_sub(1);
        let last = lines.partition_point(|line| line.text_start < end);
        for LineView { line, clusters } in placed.views(first..last) {
            let mut open: Option<(f32, f32, bool)> = None;
            let mut close = |open: &mut Option<(f32, f32, bool)>| {
                if let Some((left, right, rtl)) = open.take() {
                    boxes.push(TextBox::new(
                        Rect::from_ltrb(
                            f64::from(left),
                            f64::from(line.top),
                            f64::from(right),
                            f64::from(line.bottom),
                        ),
                        if rtl {
                            TextDirection::Rtl
                        } else {
                            TextDirection::Ltr
                        },
                    ));
                }
            };
            for cluster in clusters {
                let selected = cluster.range.start < end && cluster.range.end > start;
                if !selected || cluster.hard_break {
                    close(&mut open);
                    continue;
                }
                let (a, b) = (
                    cluster.x_at(start.max(cluster.range.start)),
                    cluster.x_at(end.min(cluster.range.end)),
                );
                let (left, right) = (a.min(b), a.max(b));
                match &mut open {
                    Some((_, open_right, rtl))
                        if *rtl == cluster.rtl && (*open_right - left).abs() < 1e-3 =>
                    {
                        *open_right = right;
                    }
                    _ => {
                        close(&mut open);
                        open = Some((left, right, cluster.rtl));
                    }
                }
            }
            close(&mut open);
        }
        boxes
    }

    /// One entry per kept line, in the painted box: its runs of one
    /// direction, each a contiguous range of the text, with the extended
    /// grapheme clusters they hold where they are painted. Lines and runs
    /// are in logical order; a cluster the layout splits into several, or
    /// that holds several, gets its proportional share of their advance, as
    /// a caret does, built on the first query and kept with the layout. A
    /// layout with no line reports one empty line box of the
    /// paragraph's line height.
    pub(crate) fn line_layouts(&self) -> &[TextLineLayout] {
        self.placed().layouts.get_or_init(|| self.lay_out_lines())
    }

    fn lay_out_lines(&self) -> Vec<TextLineLayout> {
        let placed = self.placed();
        let mut ordered = Vec::new();
        let mut layouts: Vec<TextLineLayout> = placed
            .lines
            .iter()
            .map(|line| TextLineLayout {
                top: f64::from(line.top),
                bottom: f64::from(line.bottom),
                start: line.text_start,
                runs: self.line_runs(placed.view(line), &mut ordered),
            })
            .collect();
        if layouts.is_empty() {
            layouts.push(TextLineLayout {
                top: 0.0,
                bottom: f64::from(self.lines.height),
                start: 0,
                runs: Vec::new(),
            });
        }
        layouts
    }

    /// `line`'s runs: its clusters grouped into stretches that share a
    /// direction and are contiguous in the text, in logical order, each
    /// described by grapheme. `ordered` is room for one stretch of them.
    fn line_runs<'a>(
        &self,
        line: LineView<'a>,
        ordered: &mut Vec<&'a PlacedCluster>,
    ) -> Vec<TextLineRun> {
        let mut runs = Vec::new();
        for stretch in line.clusters.chunk_by(|one, next| one.rtl == next.rtl) {
            // A stretch of one direction in visual order is contiguous in the
            // text once sorted, unless embeddings nest; split it where it is not.
            ordered.clear();
            ordered.extend(stretch);
            ordered.sort_unstable_by_key(|cluster| cluster.range.start);
            let contiguous =
                |one: &&PlacedCluster, next: &&PlacedCluster| one.range.end == next.range.start;
            runs.extend(
                ordered
                    .chunk_by(contiguous)
                    .map(|clusters| self.line_run(clusters)),
            );
        }
        runs.sort_unstable_by_key(|run: &TextLineRun| {
            run.characters.first().map(|first| first.range.start)
        });
        runs
    }

    /// One run of logically ordered, contiguous `clusters`, by grapheme.
    fn line_run(&self, clusters: &[&PlacedCluster]) -> TextLineRun {
        let start = clusters[0].range.start;
        let end = clusters[clusters.len() - 1].range.end;
        let mut cluster_idx = 0;
        // A grapheme is one cluster in most text.
        let mut characters = Vec::with_capacity(clusters.len());
        characters.extend(graphemes(&self.shaping.text[start..end]).map(|grapheme| {
            let range = start + grapheme.start..start + grapheme.end;
            while cluster_idx < clusters.len() && clusters[cluster_idx].range.end <= range.start {
                cluster_idx += 1;
            }
            let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
            for cluster in &clusters[cluster_idx..] {
                if cluster.range.start >= range.end {
                    break;
                }
                for x in [
                    cluster.x_at(range.start.max(cluster.range.start)),
                    cluster.x_at(range.end.min(cluster.range.end)),
                ] {
                    left = left.min(x);
                    right = right.max(x);
                }
            }
            TextCharacter {
                range,
                left: f64::from(left),
                right: f64::from(right),
            }
        }));
        TextLineRun {
            direction: if clusters[0].rtl {
                TextDirection::Rtl
            } else {
                TextDirection::Ltr
            },
            characters,
        }
    }

    /// One entry per kept line, in the painted box.
    ///
    /// `hard_break` is true on a line that ends at an explicit break or at
    /// the end of the paragraph, as Flutter's `LineMetrics.hardBreak`; the
    /// last kept line of truncated text ends at neither. `width` leaves out
    /// trailing whitespace and `left` is where the line's visible text
    /// starts; `end_index` leaves out the line's hard break,
    /// which `end_including_newline` keeps. A layout with no line reports one
    /// line box of the paragraph's line height.
    pub(crate) fn line_metrics(&self) -> Vec<LineMetrics> {
        let whole = self.shaping.text.len();
        let mut metrics: Vec<LineMetrics> = self
            .shown_lines()
            .enumerate()
            .map(|(number, shown)| {
                let hang = if self.shaping.is_rtl() {
                    shown.hang
                } else {
                    0.0
                };
                let (range, own_end) = (
                    shown.text_range(self.kept_text),
                    shown.line.text_range().end,
                );
                let text = &self.shaping.text[range.clone()];
                let without_newline = text.trim_end_matches(is_line_break);
                // An ellipsis that stands for the lines below goes on with the text.
                let goes_on = range.end > own_end;
                let ends = shown.line.break_reason() == BreakReason::Explicit || own_end >= whole;
                LineMetrics::new(
                    ends && !goes_on,
                    f64::from(shown.baseline - shown.top),
                    f64::from(shown.bottom - shown.baseline),
                    f64::from(shown.baseline - shown.top),
                    f64::from(shown.bottom - shown.top),
                    f64::from(shown.width),
                    f64::from(shown.start + hang),
                    f64::from(shown.baseline),
                    number,
                    range.start,
                    range.start + without_newline.len(),
                    range.start + without_newline.trim_end().len(),
                    range.end,
                )
            })
            .collect();
        if metrics.is_empty() {
            let height = f64::from(self.lines.height);
            metrics.push(LineMetrics::new(
                true,
                height * 0.8,
                height * 0.2,
                height * 0.8,
                height,
                0.0,
                0.0,
                height * 0.8,
                0,
                0,
                0,
                0,
                0,
            ));
        }
        metrics
    }

    /// The word at `position` in the kept text (see
    /// [`word_at`] for the tie-break).
    pub(crate) fn word_boundary(&self, position: TextPosition) -> TextRange {
        let (start, end) = word_at(&self.shaping.text[..self.kept_text], position.offset);
        TextRange::new(start, end)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::parley_text::ParagraphSpec;
    use crate::text_layout::{FontCollection, TextContext};
    use crate::typography::{Hyphens, SharedText, TextIndent, TextOverflow, TextStyle, TextWrap};
    use flui_foundation::TextDirection;

    use crate::text_boundaries::word_segments;

    /// Word boundaries come from ICU4X's segmenter over the text rather
    /// than from the layout's cluster flags, because the layout holds a
    /// space where the text has the CR of a CR LF. Away from CR the two are
    /// the same segmenter and agree: every segment start is a cluster Parley
    /// marks as a boundary, and no other cluster is. Fails if the segmenter
    /// FLUI builds differs from the one Parley marks clusters with (another
    /// constructor, the dictionary of Thai on one side only). Parley is not given the one of Chinese
    /// and Japanese (`Dictionaries::OF_LINES`), so its flags do not tell those words.
    #[test]
    fn word_boundaries_agree_with_the_layouts_clusters() {
        let corpus = [
            "Hello, world! don't stop at 3.14 or foo_bar.",
            "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}, \u{43c}\u{438}\u{440}! \
             \u{41a}\u{430}\u{43a} \u{434}\u{435}\u{43b}\u{430}?",
            "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}",
            "ภาษาไทยมีคำ, ខ្ញុំចង់ទៅផ្សារ",
        ];
        let fonts = FontCollection::new();
        let mut context = TextContext::new(&fonts);
        for text in corpus {
            let spans: Vec<(SharedText, Option<TextStyle>)> = vec![(text.into(), None)];
            let paragraph = context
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
                    language: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    wrap: TextWrap::Wrap,
                    overflow: TextOverflow::Visible,
                    hyphens: Hyphens::Manual,
                    word_break: crate::typography::WordBreak::Normal,
                    indent: TextIndent::None,
                    max_height: None,
                })
                .expect("valid fixture shapes");
            let mut marked = BTreeSet::new();
            for line in paragraph
                .parley_lines()
                .expect("a layout holds the text")
                .lines()
            {
                for run in line.runs() {
                    for cluster in run.clusters() {
                        if cluster.is_word_boundary() {
                            marked.insert(cluster.text_range().start);
                        }
                    }
                }
            }
            let segmented: BTreeSet<usize> =
                word_segments(text).map(|segment| segment.start).collect();
            assert_eq!(segmented, marked, "{text:?}");
        }
    }
}
