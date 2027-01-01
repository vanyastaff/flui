//! The box around a text as it is laid out, which a gradient it is filled with is laid over
//! (ADR-0509 §2).

use std::ops::Range;

use flui_foundation::geometry::Rect;
use parley::{Alignment, BreakReason};

use super::ParagraphLayout;
use super::shown::{ShownLine, Shows};
use crate::parley_text::line_ends::hangs;
use crate::text_boundaries::is_line_break;

impl ParagraphLayout {
    /// The box around the kept lines: from the left of the leftmost to the right of the
    /// rightmost, white space a line ends with left out, and from the top of the first to the
    /// bottom of the last. `None` where they show nothing.
    pub(crate) fn box_of_text(&self) -> Option<Rect<f64>> {
        let stands_in = !self.shaping.indent().is_none();
        let (left, right) = if stands_in || self.counts_white_space() {
            let whole = 0..self.shaping.text.len();
            self.shown_lines()
                .filter_map(|line| self.sides_of(&line, &whole, true))
                .reduce(around)?
        } else {
            // Without an indent every line stands beside its box's middle or an edge of it, so no
            // line leaves the sides of the widest.
            let left = self.line_start(0.0, self.lines.widest);
            (left, left + self.lines.widest)
        };
        (left < right).then(|| box_from(left, 0.0, right, self.lines.height))
    }

    /// [`box_of_text`](Self::box_of_text) of the text's bytes `part` alone: around what of each
    /// kept line is theirs, an ellipsis left out, and as tall as the lines that show some of it.
    pub(crate) fn box_of_part(&self, part: &Range<usize>) -> Option<Rect<f64>> {
        self.shown_lines()
            .skip_while(|line| line.line.text_range().end <= part.start)
            .take_while(|line| line.line.text_range().start < part.end)
            .filter_map(|line| {
                let sides = self.sides_of(&line, part, false)?;
                Some((sides, (line.top, line.bottom)))
            })
            .reduce(|(sides, (top, _)), (also, (_, bottom))| (around(sides, also), (top, bottom)))
            .filter(|((left, right), _)| left < right)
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
    ///
    /// The text is asked first, which is read once whatever widths it is laid out at: the lines
    /// of most stay counted and are not placed for this.
    fn counts_white_space(&self) -> bool {
        let text = &self.shaping.text;
        let ends_in_white_space =
            |line: &str| line.trim_end_matches(is_line_break).ends_with(hangs);
        let some_line_does = || text.split_inclusive(is_line_break).any(ends_in_white_space);
        self.shaping.hard_white_space.get_or_init(some_line_does)
            && self.shown_lines().any(|line| {
                line.line.break_reason() != BreakReason::Regular
                    && ends_in_white_space(&text[line.line.text_range()])
            })
    }

    /// Where a line that stands `indent` in and shows `width` starts in the paragraph's box: where
    /// Parley's alignment puts a line as wide that ends hard, which no justified text stretches.
    pub(super) fn line_start(&self, indent: f32, width: f32) -> f32 {
        // Subtracted in the order Parley does, which rounds alike.
        self.start_of_free(self.alignment_width - indent - width)
    }

    /// Where a line that leaves `free` of the box starts in it.
    pub(super) fn start_of_free(&self, free: f32) -> f32 {
        let rtl = self.shaping.is_rtl();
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

pub(super) fn box_from(left: f32, top: f32, right: f32, bottom: f32) -> Rect<f64> {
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
