//! The box around a text as it is laid out, which a gradient it is filled with is laid over
//! (ADR-0509 §2).

use std::ops::Range;

use flui_foundation::geometry::Rect;
use parley::{Alignment, BreakReason};

use super::shown::{ShownLine, Shows};
use super::{ParagraphLayout, SpanEnds};
use crate::parley_text::line_ends::hangs;
use crate::text_boundaries::is_line_break;

impl ParagraphLayout {
    /// The box around the kept lines: from the left of the leftmost to the right of the
    /// rightmost, white space a line ends with left out, and from the top of the first to the
    /// bottom of the last. `None` where they show nothing.
    pub(crate) fn box_of_text(&self) -> Option<Rect<f64>> {
        let (left, right) = if self.counts_white_space() {
            let whole = 0..self.shaping.text.len();
            self.shown_lines()
                .filter_map(|line| self.sides_of(&line, &whole, true))
                .reduce(around)?
        } else {
            // Every line stands beside its box's middle or an edge of it, so no line leaves the
            // sides of the widest.
            let left = self.line_start(self.lines.widest);
            (left, left + self.lines.widest)
        };
        (left < right).then(|| box_from(left, 0.0, right, self.lines.height))
    }

    /// [`box_of_text`](Self::box_of_text) of the shaped spans `spans` alone: around what of each
    /// kept line is theirs, an ellipsis left out, and as tall as the lines they stand on.
    pub(crate) fn box_of_spans(&self, spans: Range<usize>) -> Option<Rect<f64>> {
        let ends = SpanEnds::of(&self.shaping.spans);
        let bytes = ends.start_of(spans.start)..ends.start_of(spans.end);
        let mut sides: Option<(f32, f32)> = None;
        let mut stands: Option<(f32, f32)> = None;
        for line in self.shown_lines() {
            let text = line.line.text_range();
            if text.start >= bytes.end {
                break;
            }
            if text.end <= bytes.start {
                continue;
            }
            let (top, _) = stands.unwrap_or((line.top, line.bottom));
            stands = Some((top, line.bottom));
            let own = self.sides_of(&line, &bytes, false);
            sides = sides.into_iter().chain(own).reduce(around);
        }
        sides
            .filter(|(left, right)| left < right)
            .zip(stands)
            .map(|((left, right), (top, bottom))| box_from(left, top, right, bottom))
    }

    /// The left and the right side of what `line` shows of `bytes`, white space it ends with
    /// left out and an ellipsis with `ellipsis` alone.
    fn sides_of(
        &self,
        line: &ShownLine<'_>,
        bytes: &Range<usize>,
        ellipsis: bool,
    ) -> Option<(f32, f32)> {
        let start = line.line.text_range().start;
        let shown = self.shaping.text[line.line.text_range()].trim_end_matches(hangs);
        let shown = start..start + shown.len();
        line.pieces()
            .filter(|piece| match &piece.shows {
                Shows::Cluster(cluster) => {
                    let at = cluster.text_range().start;
                    bytes.contains(&at) && shown.contains(&at)
                }
                Shows::Ellipsis(_) => ellipsis,
            })
            .map(|piece| (piece.left, piece.right))
            .reduce(around)
    }

    /// Whether a kept line is measured with white space it ends with. White space before a hard
    /// break or the end of the text hangs only as far as it leaves the box (CSS Text 4 § 4.3.2).
    fn counts_white_space(&self) -> bool {
        self.shown_lines().any(|line| {
            let text = self.shaping.text[line.line.text_range()].trim_end_matches(is_line_break);
            line.line.break_reason() != BreakReason::Regular && text.ends_with(hangs)
        })
    }

    /// Where a line that shows `width` starts in the paragraph's box: where Parley's alignment
    /// puts a line as wide that ends hard, which no justified text stretches.
    pub(super) fn line_start(&self, width: f32) -> f32 {
        let rtl = self.shaping.layout.is_rtl();
        let free = self.alignment_width - width;
        match self.alignment {
            _ if free <= 0.0 => {
                if rtl {
                    free
                } else {
                    0.0
                }
            }
            Some(Alignment::Right) => free,
            Some(Alignment::Center) => free * 0.5,
            Some(Alignment::Justify) if rtl => free,
            _ => 0.0,
        }
    }
}

fn box_from(left: f32, top: f32, right: f32, bottom: f32) -> Rect<f64> {
    Rect::from_ltrb(
        f64::from(left),
        f64::from(top),
        f64::from(right),
        f64::from(bottom),
    )
}

/// The sides of the two stretches together.
fn around((left, right): (f32, f32), (also_left, also_right): (f32, f32)) -> (f32, f32) {
    (left.min(also_left), right.max(also_right))
}
