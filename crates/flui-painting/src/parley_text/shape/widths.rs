//! A laid-out paragraph taken to other widths (ADR-0491): its lines are counted
//! from what its shaping holds ([`LineEnds`]), and stand in a layout only once
//! something reads where they stand.

use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use parley::{Alignment, Layout};

use super::display::glyph_overhang;
use super::{ParagraphLayout, SpanBrush, break_width, one_break_per_crlf, trim_hard_breaks};
use crate::parley_text::line_ends::LineEnds;

/// What other widths make of a laid-out paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(crate) enum Moved {
    /// Its lines end and stand where they did: what it was painted as paints it still.
    Nothing,
    /// Its lines end or stand elsewhere. What was read off them before goes, and then
    /// [`place_read_lines`](ParagraphLayout::place_read_lines) is owed.
    Lines,
    /// Only laying it out tells its lines: the paragraph is good for
    /// [`TextContext::relayout`](crate::TextContext) and nothing else.
    Unknown,
}

/// Lines that were counted and that the shaping's own layout does not hold.
#[derive(Debug)]
pub(super) struct Counted {
    pub(super) ends: Arc<LineEnds>,
    /// How many the text breaks into.
    pub(super) total: usize,
    /// The width they were counted at.
    width: f32,
    /// How far past what is seen of a line the whitespace it ends with may hang.
    pub(super) hang: f32,
    /// The layout that holds them, made at the first read of where they stand.
    placed: OnceLock<Box<Layout<SpanBrush>>>,
}

impl ParagraphLayout {
    /// Lays this paragraph out at least `min_width` wide with its lines broken at
    /// `max_width`, both valid, as laying its spans out would. It shapes nothing and
    /// places nothing.
    ///
    /// [`Moved::Unknown`] for a paragraph that is cut or justified, or whose lines
    /// sums do not tell ([`LineEnds::lines_at`]).
    pub(crate) fn move_to_widths(&mut self, min_width: f32, max_width: Option<f32>) -> Moved {
        if self.ellipsized {
            return Moved::Unknown;
        }
        let width = break_width(max_width);
        let alignment_width = min_width.max(self.lines.reach);
        let stand =
            self.alignment.is_none() || alignment_width.to_bits() == self.alignment_width.to_bits();
        if stand && self.stable_widths.move_to(width) {
            self.alignment_width = alignment_width;
            return Moved::Nothing;
        }
        if self.alignment != Some(Alignment::Justify) && self.count_lines(min_width, width) {
            Moved::Lines
        } else {
            Moved::Unknown
        }
    }

    /// Takes the lines a box between `min_width` and `width` wide has; `false`
    /// where they are to be laid out instead.
    fn count_lines(&mut self, min_width: f32, width: f32) -> bool {
        if self.counted.is_some() {
            self.stable_widths.forget();
        }
        let Some(ends) = self.line_ends() else {
            return false;
        };
        let limit = self.max_lines.map_or(usize::MAX, NonZeroUsize::get);
        let Some(lines) = ends.lines_at(width, limit) else {
            return false;
        };
        let dropped = lines.total > lines.kept;
        if dropped && self.cuts {
            return false;
        }
        let Some(kept) = self.lines.recounted(&lines) else {
            return false;
        };
        self.lines = kept;
        self.dropped = dropped;
        self.alignment_width = min_width.max(lines.reach);
        self.stable_widths = lines.stable;
        self.kept_text = if dropped {
            trim_hard_breaks(&self.shaping.text, lines.text_end)
        } else {
            self.shaping.text.len()
        };
        self.placed = OnceLock::new();
        self.line_layouts = OnceLock::new();
        let counted = Counted {
            ends,
            total: lines.total,
            width,
            hang: lines.hang,
            placed: OnceLock::new(),
        };
        match &mut self.counted {
            Some(held) => **held = counted,
            None => self.counted = Some(Box::new(counted)),
        }
        true
    }

    /// Where the lines may end. The first width that moves the lines of a shaping reads
    /// nothing and is left to Parley, which breaks them once: the table is read with two
    /// breakings of a copy, which a text laid out at two widths and left there does not
    /// earn back.
    fn line_ends(&self) -> Option<Arc<LineEnds>> {
        let read = || {
            let text = one_break_per_crlf(&self.shaping.text);
            LineEnds::read(self.shaping.layout.clone(), &text).map(Arc::new)
        };
        let ends = &self.shaping.ends;
        if ends.get().is_none() && self.shaping.moved.set(()).is_ok() {
            return None;
        }
        ends.get_or_init(|| self.shaping.one_line_box.then(read).flatten())
            .clone()
    }

    /// Puts the lines [`move_to_widths`](Self::move_to_widths) counted into the
    /// shaping's own layout, a copy of one the shape cache shares, where something has
    /// read the ones before: lines read at each width are placed at each, and copy
    /// nothing after the first. Asked again before the next width, it does nothing.
    ///
    /// Until Parley has placed the last of them they are counted lines no layout holds,
    /// so a panic of its own leaves a paragraph that answers for its new widths.
    pub(crate) fn place_read_lines(&mut self) {
        let aligned = self.aligned();
        let Some(counted) = &self.counted else {
            return;
        };
        if counted.placed.get().is_some() || self.read.take().is_none() {
            return;
        }
        // Read off lines that hold every glyph, which the ones Parley stopped among do not.
        counted
            .ends
            .overhang(|| glyph_overhang(&self.shaping.layout));
        let shaping = self.shaping.to_mut();
        shaping.ink = OnceLock::new();
        counted
            .ends
            .place(counted.width, &mut shaping.layout, aligned);
        self.counted = None;
    }

    /// The layout that holds the paragraph's lines, for what reads where they
    /// stand: a painting, a caret, a hit test. Read from now on, they are placed
    /// as the paragraph moves to its next widths.
    pub(in crate::parley_text) fn layout(&self) -> &Layout<SpanBrush> {
        let _ = self.read.set(());
        let Some(counted) = &self.counted else {
            return &self.shaping.layout;
        };
        counted.placed.get_or_init(|| {
            let mut layout = Box::new(self.shaping.layout.clone());
            counted
                .ends
                .place(counted.width, &mut layout, self.aligned());
            layout
        })
    }

    /// How the box's width places the lines, and that width, where it does.
    fn aligned(&self) -> Option<(Alignment, f32)> {
        self.alignment
            .map(|alignment| (alignment, self.alignment_width))
    }
}
