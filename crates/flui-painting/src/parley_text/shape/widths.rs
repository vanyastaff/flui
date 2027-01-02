//! A laid-out paragraph taken to other widths (ADR-0491): its lines are counted
//! from what its shaping holds ([`LineEnds`]), and stand in a layout only once
//! something reads where they stand.

use std::num::NonZeroUsize;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use parley::{Alignment, Layout};

use super::cutting::LinesInABox;

use super::label::LabelRow;
use super::{
    Hyphenated, KeptLines, NoBrush, ParagraphLayout, allocated, break_width, is_balanced,
    narrowest_width, one_break_per_crlf, trim_hard_breaks,
};
use crate::display_list::InkBox;
use crate::parley_text::line_ends::{LineEnds, Lines};
use crate::parley_text::stable_widths::StableWidths;
use crate::typography::TextWrap;

/// What other widths make of a laid-out paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(crate) enum ReflowOutcome {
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
pub(super) struct CountedLines {
    pub(super) ends: Arc<LineEnds>,
    /// How many the text breaks into, or more than are kept where some are left out.
    pub(super) total: usize,
    /// The width they were counted at.
    width: f32,
    /// How many of them end where that width ends them; the ones after run to hard breaks.
    above: usize,
    /// How far past what is seen of a line the whitespace it ends with may hang.
    pub(super) hang: f32,
    /// The layout that holds them, made at the first read of where they stand; a label has its own.
    placed: OnceLock<Box<Layout<NoBrush>>>,
    /// What those of a label ink, once it is asked.
    pub(super) ink: OnceLock<Option<InkBox>>,
}

impl CountedLines {
    /// The same lines, in no layout.
    pub(super) fn to_measure(&self) -> Self {
        Self {
            ends: Arc::clone(&self.ends),
            total: self.total,
            width: self.width,
            above: self.above,
            hang: self.hang,
            placed: OnceLock::new(),
            ink: OnceLock::new(),
        }
    }
}

impl ParagraphLayout {
    /// Lays this paragraph out at least `min_width` wide with its lines broken at
    /// `max_width`, both valid, in a box `max_height` high at most, as laying its spans out
    /// would. It shapes nothing and places nothing.
    ///
    /// [`ReflowOutcome::Unknown`] for a paragraph that is justified, or whose lines sums do not
    /// tell ([`LineEnds::lines_at`]), unless hard breaks alone end them.
    pub(crate) fn move_to_box(
        &mut self,
        min_width: f32,
        max_width: Option<f32>,
        max_height: Option<f32>,
    ) -> ReflowOutcome {
        let truncated = self.is_truncated();
        let box_width = break_width(max_width);
        let alignment_width = self.allocated(min_width, box_width, self.lines.reach);
        let height = self.lines.height;
        let lines = LinesInABox {
            truncated,
            balanced: self.wrap == TextWrap::Balance,
            too_wide: self.lines.reach > box_width,
        };
        let as_high = self.cutting.as_mut().is_none_or(|cutting| {
            self.shaping.layout().is_some_and(|layout| {
                cutting.move_to_height(max_height, layout, self.max_lines, height, lines)
            })
        });
        let stand = as_high
            && (self.alignment.is_none()
                || alignment_width.to_bits() == self.alignment_width.to_bits());
        let width = self.broken_at(box_width);
        if stand && self.stable_widths.move_to(width) {
            self.alignment_width = alignment_width;
            return ReflowOutcome::Nothing;
        }
        if stand && let Some(stable_widths) = self.widths_it_fits(width) {
            self.stable_widths = stable_widths;
            self.alignment_width = alignment_width;
            return ReflowOutcome::Nothing;
        }
        if !stand
            && self.shaping.label().is_some()
            && let Some(stable_widths) = self.widths_it_fits(width)
        {
            // Its box alone places the line of a label, which is one breaking as long as it fits.
            self.stable_widths = stable_widths;
            self.alignment_width = alignment_width;
            self.forget_lines();
            return ReflowOutcome::Lines;
        }
        if self.cut_again(min_width, box_width) {
            return ReflowOutcome::Lines;
        }
        if self.alignment != Some(Alignment::Justify)
            && self.count_lines(min_width, box_width, width)
        {
            ReflowOutcome::Lines
        } else {
            ReflowOutcome::Unknown
        }
    }

    /// The width a box `box_width` wide breaks lines at that are not balanced: none where the text
    /// does not wrap, but for lines that are cut to the box.
    fn broken_at(&self, box_width: f32) -> f32 {
        if self.wrap.wraps() || self.cutting.is_some() {
            box_width
        } else {
            f32::MAX
        }
    }

    /// Whether a box `max_width` wide is known to end the lines where they end now.
    pub(in crate::parley_text) fn lines_stand_at(&self, max_width: Option<f32>) -> bool {
        let width = self.broken_at(break_width(max_width));
        self.stable_widths.holds(width) || self.widths_it_fits(width).is_some()
    }

    /// The widths at which every line ends at a hard break as it does now, `width` among them;
    /// `None` where one does not fit it, or where that takes a breaking to tell.
    fn widths_it_fits(&self, width: f32) -> Option<StableWidths> {
        if let Some(label) = self.shaping.label() {
            let advance = label.line.advance;
            let is_one_line = self.counted_lines.is_none() && advance <= width;
            return is_one_line.then(|| StableWidths::around(width, advance, f32::INFINITY));
        }
        // Counted lines stand in no layout: the one it has was broken at a width before theirs.
        let broken = self.cutting.is_none() && self.counted_lines.is_none();
        broken
            .then(|| self.shaping.layout())
            .flatten()
            .and_then(|layout| StableWidths::of_lines_that_fit(layout, width))
            // The end of such a line is not the farthest its pen comes.
            .filter(|_| !self.shaping.steps_back())
    }

    /// How wide the paragraph is in a box between `min_width` and `box_width` wide, its lines
    /// reaching `reach`.
    fn allocated(&self, min_width: f32, box_width: f32, reach: f32) -> f32 {
        allocated(
            min_width,
            box_width,
            reach,
            self.wrap.wraps() && self.cutting.is_none(),
        )
    }

    /// Cuts the lines to a box between `min_width` and `box_width` wide where hard breaks alone
    /// end them, so that they stand as the shaping has them; `false` where a width ends one.
    fn cut_again(&mut self, min_width: f32, box_width: f32) -> bool {
        let Some(cutting) = &mut self.cutting else {
            return false;
        };
        let Some(layout) = self.shaping.layout() else {
            return false;
        };
        let text = &self.shaping.text;
        let Some(lines) = cutting.cut_hard_lines(layout, text, box_width, self.max_lines) else {
            return false;
        };
        self.lines = KeptLines::of(
            layout,
            lines.kept,
            &cutting.lines,
            lines.reach,
            self.lines.line_height,
        )
        .at_the_foot_of_the_text(layout, &cutting.lines, || cutting.boxes.clone());
        self.take(&lines, min_width, box_width, lines.stable(box_width));
        true
    }

    /// Takes the lines a box between `min_width` and `box_width` wide has, broken at `width`;
    /// `false` where they are to be laid out instead.
    fn count_lines(&mut self, min_width: f32, box_width: f32, width: f32) -> bool {
        let Some(ends) = self.line_ends() else {
            return false;
        };
        let Some(mut lines) = self.lines_counted_at(&ends, width) else {
            return false;
        };
        let (mut width, mut stable_widths) = (width, lines.stable(width));
        if self.is_balanced(&lines) && lines.total > ends.hard_breaks() {
            let mut told = true;
            let indent = self.shaping.indent();
            let balanced = narrowest_width(width, self.shaping.content_widths().0, |width| {
                let at = ends.lines_at(width, indent, usize::MAX);
                told &= at.is_some();
                at.is_some_and(|at| at.total == lines.total)
            });
            if !told {
                return false;
            }
            let Some(broken) = self.lines_counted_at(&ends, balanced) else {
                return false;
            };
            (width, lines) = (balanced, broken);
            stable_widths = stable_widths.down_to(lines.fits.min(width));
        }
        let Some(kept_lines) = self.lines.recounted(&lines) else {
            return false;
        };
        self.lines = kept_lines;
        self.take(&lines, min_width, box_width, stable_widths);
        if lines.total == 1 && self.is_label() {
            self.counted_lines = None;
            return true;
        }
        let cut = self
            .cutting
            .as_ref()
            .map_or(0, |cutting| cutting.lines.len());
        let hang = ends.hang_at_an_edge(lines.hang);
        let counted_lines = CountedLines {
            ends,
            total: lines.total,
            width,
            above: if cut == 0 {
                usize::MAX
            } else {
                lines.kept - cut
            },
            hang,
            placed: OnceLock::new(),
            ink: OnceLock::new(),
        };
        match &mut self.counted_lines {
            Some(held) => **held = counted_lines,
            None => self.counted_lines = Some(Box::new(counted_lines)),
        }
        true
    }

    /// The lines `ends` tells of a box `width` wide, cut to it where an ellipsis cuts them.
    fn lines_counted_at(&mut self, ends: &LineEnds, width: f32) -> Option<Lines> {
        match &mut self.cutting {
            Some(cutting) => {
                let layout = self.shaping.layout()?;
                cutting.count_lines(ends, layout, &self.shaping.text, width, self.max_lines)
            }
            None => ends.lines_at(
                width,
                self.shaping.indent(),
                self.max_lines.map_or(usize::MAX, NonZeroUsize::get),
            ),
        }
    }

    /// Whether `lines`, as many as the box has room for, are to be of about one length.
    fn is_balanced(&self, lines: &Lines) -> bool {
        let hides = self.cutting.as_ref().is_some_and(|cutting| cutting.hides());
        is_balanced(self.wrap, lines.total, lines.total > lines.kept || hides)
    }

    /// Takes what `lines`, the ones kept now, say of the paragraph in a box between `min_width`
    /// and `box_width` wide, one of `stable_widths`, which have the same ones.
    fn take(&mut self, lines: &Lines, min_width: f32, box_width: f32, stable_widths: StableWidths) {
        self.dropped = lines.total > lines.kept;
        self.alignment_width = self.allocated(min_width, box_width, lines.reach);
        self.stable_widths = stable_widths;
        let text = &self.shaping.text;
        self.kept_text = match &self.cutting {
            Some(cutting) => cutting.kept_text(text, lines),
            None if self.dropped => trim_hard_breaks(text, lines.text_end),
            None => text.len(),
        };
        self.forget_lines();
    }

    /// Where the lines may end. The first width that moves the lines of a shaping reads
    /// nothing and is left to Parley, which breaks them once: the table is read with two or three
    /// breakings of a copy, which a text laid out at two widths and left there does not
    /// earn back.
    fn line_ends(&self) -> Option<Arc<LineEnds>> {
        if let Some(label) = self.shaping.label() {
            let read = || label.line_ends(&self.shaping.text, &self.shaping.breaks);
            return self
                .shaping
                .ends
                .get_or_init(|| read().map(Arc::new))
                .clone();
        }
        let layout = self.shaping.layout()?;
        let read = || {
            let text = one_break_per_crlf(&self.shaping.text);
            let of = Hyphenated {
                text: &text,
                breaks: &self.shaping.breaks,
            };
            LineEnds::read(layout.clone(), of, self.cutting.is_some()).map(Arc::new)
        };
        let ends = &self.shaping.ends;
        if ends.get().is_none() && self.shaping.moved.set(()).is_ok() {
            return None;
        }
        ends.get_or_init(|| self.shaping.one_line_box.then(read).flatten())
            .clone()
    }

    /// Puts the lines [`move_to_box`](Self::move_to_box) counted into the
    /// shaping's own layout, a copy of one the shape cache shares, where something has
    /// read the ones before: lines read at each width are placed at each, and copy
    /// nothing after the first. Asked again before the next width, it does nothing.
    ///
    /// Until Parley has placed the last of them they are counted lines no layout holds,
    /// so a panic of its own leaves a paragraph that answers for its new widths.
    pub(crate) fn place_read_lines(&mut self) {
        let Some(counted_lines) = self.counted_lines.as_ref().filter(|_| !self.is_label()) else {
            return;
        };
        if counted_lines.placed.get().is_some() || !std::mem::take(self.read.get_mut()) {
            return;
        }
        // Read off lines that hold every glyph, which the ones Parley stopped among do not.
        self.shaping.glyph_overhang();
        self.stand();
    }

    /// Has the paragraph's own layout hold its lines, where they were counted and it does not.
    pub(in crate::parley_text) fn stand(&mut self) {
        if self.is_label() {
            // It holds them as they were counted.
            return;
        }
        let aligned = self.aligned();
        let Some(counted_lines) = &mut self.counted_lines else {
            return;
        };
        let placed = counted_lines.placed.take();
        let shaping = Arc::make_mut(&mut self.shaping);
        let parted = shaping.words_parted();
        shaping.ink = OnceLock::new();
        if let Some(placed) = placed {
            *shaping.layout_mut() = *placed;
        } else {
            let (width, above) = (counted_lines.width, counted_lines.above);
            let indent = shaping.indent();
            counted_lines
                .ends
                .place(width, indent, above, shaping.layout_mut(), aligned);
        }
        shaping.lines_moved(parted);
        self.counted_lines = None;
        // The shaping is its own now, whoever shared it.
        self.lent = None;
    }

    /// The layout that holds the paragraph's lines, for what reads where they
    /// stand: a painting, a caret, a hit test; `None` where a [`Label`](super::Label) does. Read
    /// from now on, they are placed as the paragraph moves to its next widths.
    pub(in crate::parley_text) fn parley_lines(&self) -> Option<&Layout<NoBrush>> {
        let layout = self.shaping.layout()?;
        self.read.store(true, Ordering::Relaxed);
        let Some(counted_lines) = &self.counted_lines else {
            return Some(layout);
        };
        let placed = counted_lines.placed.get_or_init(|| {
            let mut layout = Box::new(layout.clone());
            counted_lines.ends.place(
                counted_lines.width,
                self.shaping.indent(),
                counted_lines.above,
                &mut layout,
                self.aligned(),
            );
            layout
        });
        Some(placed)
    }

    /// The kept lines of a label, each where its box puts it; none of a layout.
    pub(super) fn label_rows(&self) -> impl Iterator<Item = LabelRow<'_>> {
        let rows = self.shaping.label().into_iter().flat_map(|label| {
            let counted_lines = self.counted_lines.as_deref();
            let broken = counted_lines.into_iter().flat_map(move |counted_lines| {
                let spans = (0..).zip(counted_lines.ends.spans(counted_lines.width));
                spans.map(|(above, span)| label.row(span, above))
            });
            let unbroken = counted_lines.is_none().then(|| label.unbroken());
            unbroken.into_iter().chain(broken).take(self.kept())
        });
        rows.map(|row| row.starting_at(self.start_of_free(row.free_in(self.alignment_width))))
    }

    /// What `read` answers of where the lines stand, which nothing reads at the next widths: a
    /// text out of view that is measured once is not placed at each width from then on.
    pub(crate) fn read_once<R>(&self, read: impl FnOnce() -> R) -> R {
        let before = self.read.load(Ordering::Relaxed);
        let answer = read();
        self.read.store(before, Ordering::Relaxed);
        answer
    }

    /// Whether the kept lines are counted and no layout holds them: what reads where they stand
    /// has them placed.
    pub(super) fn awaits_placing(&self) -> bool {
        let counted_lines = self.counted_lines.as_ref();
        !self.is_label()
            && counted_lines.is_some_and(|counted_lines| counted_lines.placed.get().is_none())
    }

    /// What is held of lines that were counted beside the table they were counted from, in bytes.
    pub(in crate::parley_text) fn counted_bytes(&self) -> usize {
        self.counted_lines
            .as_ref()
            .map_or(0, |_| size_of::<CountedLines>())
    }

    /// Whether no line the box ends is left out of the kept ones.
    pub(in crate::parley_text) fn keeps_every_line(&self) -> bool {
        self.parley_lines()
            .map_or(!self.dropped, |layout| self.kept() == layout.len())
    }

    /// How the box's width places the lines, and that width, where it does.
    fn aligned(&self) -> Option<(Alignment, f32)> {
        self.alignment
            .map(|alignment| (alignment, self.alignment_width))
    }
}
