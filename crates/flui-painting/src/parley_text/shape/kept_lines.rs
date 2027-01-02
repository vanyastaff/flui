//! What the kept lines of a paragraph measure.

use parley::Layout;

use super::cutting::CutLine;
use super::line_boxes::{self, LineBoxes};
use super::shown::standing;
use super::{Hyphenated, NoBrush, ParagraphLayout};
use crate::parley_text::line_ends::Lines;

/// What a paragraph's kept lines measure, read when they are broken and placed:
/// it stands until they are broken again, whatever is asked of it.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text) struct KeptLines {
    /// How many are kept.
    pub(super) count: usize,
    /// How far right the widest line reaches, its trailing whitespace left out.
    pub(super) reach: f32,
    /// The widest line, justified text as wide as it is set.
    pub(super) widest: f32,
    /// The lines' height, or one line box of the paragraph's line height when
    /// the layout has no line.
    pub(in crate::parley_text) height: f32,
    /// The first line's.
    pub(super) line_height: f32,
    pub(super) alphabetic_baseline: f32,
    pub(super) ideographic_baseline: f32,
    pub(super) last_baseline: f32,
}

impl KeptLines {
    /// The first `count` lines of `layout`, the last of them cut as `cuts` says, which reach
    /// `reach`; a paragraph without a line stands `line_height` tall.
    pub(super) fn of(
        layout: &Layout<NoBrush>,
        count: usize,
        cuts: &[CutLine],
        reach: f32,
        line_height: f32,
    ) -> Self {
        let mut kept_lines = Self {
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
                kept_lines.line_height = line.height;
                kept_lines.alphabetic_baseline = line.baseline;
                kept_lines.ideographic_baseline = line.bottom;
            }
            kept_lines.last_baseline = line.baseline;
            kept_lines.height = line.below;
        }
        kept_lines
    }

    /// These with the first line's ideographic baseline at the foot of its text, where `layout` has
    /// a box on the line: how low the box hangs says nothing of it. `boxes` are the ones that make
    /// its lines high, asked for there alone.
    pub(super) fn at_the_foot_of_the_text(
        self,
        layout: &Layout<NoBrush>,
        cuts: &[CutLine],
        boxes: impl FnOnce() -> Option<LineBoxes>,
    ) -> Self {
        let line = layout.get(0).filter(line_boxes::has_box);
        let Some((line, boxes)) = line.and_then(|line| Some((line, boxes()?))) else {
            return self;
        };
        let cut = cuts.first().filter(|_| cuts.len() == self.count);
        let hidden = cut.and_then(|cut| cut.hidden_text.as_ref());
        let under = boxes.under_text(&line, hidden.map(|hidden| &hidden.bytes));
        Self {
            ideographic_baseline: self.alphabetic_baseline + under,
            ..self
        }
    }

    /// `lines` of the same text, every line of which has the first one's box;
    /// `None` when that many are as tall as no paragraph is.
    pub(super) fn recounted(self, lines: &Lines) -> Option<Self> {
        Some(self.of_one_box(lines.kept, lines.reach)).filter(|lines| lines.height.is_finite())
    }

    /// `count` lines of the same text that reach `reach`, where every line has the
    /// first one's box.
    pub(super) fn of_one_box(self, count: usize, reach: f32) -> Self {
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
    pub(super) fn baselines(&self) -> (f32, f32) {
        (self.alphabetic_baseline, self.last_baseline)
    }

    /// The lines of the text `of` once `layout` is justified: a line's metrics say how wide its
    /// text is, and its clusters how wide it is set. The ones cut as `cuts` says end at
    /// hard breaks, and are not stretched.
    pub(super) fn justified(
        self,
        layout: &Layout<NoBrush>,
        of: Hyphenated<'_>,
        cuts: &[CutLine],
    ) -> Self {
        let set = layout.lines().take(self.count - cuts.len()).map(|line| {
            line.metrics().indent + ParagraphLayout::visible_line_width(&line, of, true)
        });
        let cut = cuts.iter().map(|cut| cut.indent + cut.shown);
        Self {
            widest: set.chain(cut).fold(0.0_f32, f32::max),
            ..self
        }
    }
}

/// Lines `line_heights` tall one below the other, as Parley adds them up.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a height in logical pixels, which Parley answers in `f32`"
)]
pub(super) fn summed_height(line_heights: impl Iterator<Item = f32>) -> f32 {
    line_heights.map(f64::from).sum::<f64>() as f32
}
