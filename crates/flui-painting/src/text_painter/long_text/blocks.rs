//! The blocks of a long text: how much text each holds, where it lies and its
//! layout.

use std::any::Any;
use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use flui_foundation::TextEdit;
use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::Widths;
use super::cut::{Extent, cut, starts_paragraph};
use crate::display_list::ShapedParagraph;
use crate::parley_text::{ParagraphLayout, ReflowOutcome};
use crate::text_painter::decor::SpanDecor;
use crate::typography::SpanPaint;

/// A block's layout and what is painted of it, built the first time it is.
#[derive(Debug)]
pub(super) struct LaidBlock {
    pub(super) layout: ParagraphLayout,
    glyphs: RefCell<Option<Glyphs>>,
    decor: OnceLock<Option<Box<SpanDecor>>>,
    /// The left and the right side of the box around its text, once a gradient over the
    /// whole text has asked.
    sides: OnceLock<Option<(f64, f64)>>,
    /// Where the lines have the boxes in its text, once one is asked for.
    boxes: OnceCell<Box<[Option<Rect<f64>>]>>,
    pub(super) memo: LinesMemo,
}

/// What a reader of a block's lines has worked out of them and would again, kept with them: it is
/// forgotten once they end or stand elsewhere in the block, or are other lines.
///
/// Empty until its reader fills it, so a text nobody reads this way holds nothing more.
#[derive(Default)]
pub struct LinesMemo(RefCell<Option<Arc<dyn Any + Send + Sync>>>);

impl LinesMemo {
    /// What was kept, where it is a `T`.
    #[must_use]
    pub fn get<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let kept = self.0.borrow().clone();
        kept.and_then(|kept| kept.downcast().ok())
    }

    /// Keeps `made` in place of what was kept.
    pub fn keep<T: Any + Send + Sync>(&self, made: Arc<T>) {
        let replaced = self.0.replace(Some(made));
        drop(replaced);
    }
}

impl fmt::Debug for LinesMemo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kept = self.0.borrow().is_some();
        f.debug_tuple("LinesMemo").field(&kept).finish()
    }
}

/// A block's glyphs with its first line `lead` below their top.
#[derive(Debug)]
struct Glyphs {
    lead: f32,
    paragraph: Arc<ShapedParagraph>,
}

impl LaidBlock {
    fn new(layout: ParagraphLayout) -> Self {
        Self {
            layout,
            glyphs: RefCell::new(None),
            decor: OnceLock::new(),
            sides: OnceLock::new(),
            boxes: OnceCell::new(),
            memo: LinesMemo::default(),
        }
    }

    /// Forgets what is painted of the lines, which end or stand elsewhere now.
    fn lines_moved(&mut self) {
        self.glyphs = RefCell::new(None);
        self.sides = OnceLock::new();
        self.boxes = OnceCell::new();
        self.memo = LinesMemo::default();
        if let Some(Some(decor)) = self.decor.get_mut() {
            decor.lines_moved();
        }
    }

    /// The left and the right side of the box around its text; `None` where it shows
    /// nothing.
    fn sides(&self) -> Option<(f64, f64)> {
        let of_text = |text: Rect<f64>| (text.left(), text.right());
        *self
            .sides
            .get_or_init(|| self.layout.box_of_text().map(of_text))
    }

    /// Where the block's lines have each box of its text, in text order, `None` for one they
    /// do not show.
    pub(super) fn box_rects(&self) -> &[Option<Rect<f64>>] {
        self.boxes.get_or_init(|| self.layout.box_rects().into())
    }

    /// The block's glyphs with its first line `lead` below their top, built again
    /// only for another `lead`. They take the fill they are drawn in.
    ///
    /// The cell is free while they are built: collecting glyphs reports through
    /// `tracing`, whose subscriber may paint the same text.
    pub(super) fn glyphs(&self, lead: f32) -> Arc<ShapedParagraph> {
        if let Some(built) = &*self.glyphs.borrow()
            && built.lead == lead
        {
            return Arc::clone(&built.paragraph);
        }
        let paragraph = Arc::new(self.layout.to_shaped().lowered(lead));
        let replaced = self.glyphs.replace(Some(Glyphs {
            lead,
            paragraph: Arc::clone(&paragraph),
        }));
        drop(replaced);
        paragraph
    }

    /// What `paint`, the whole text's, draws besides glyphs, if anything. Its
    /// shadows are left out: the painter casts them from the glyphs.
    pub(super) fn decor(&self, paint: SpanPaint<'_>) -> Option<&SpanDecor> {
        let bars = SpanPaint {
            shadows: None,
            ..paint
        };
        self.decor
            .get_or_init(|| SpanDecor::of_paints(std::iter::once(bars)))
            .as_deref()
    }
}

/// A few whole paragraphs of the text in one layout, and where they lie in it.
///
/// Its measures stand while [`laid`](Self::laid) does; where it lies among the
/// lines and down the text is set by [`Blocks::place`].
#[derive(Debug)]
pub(super) struct Block {
    /// Its first byte in the text.
    pub(super) start: usize,
    extent: Extent,
    /// How many lines are above it.
    pub(super) first_line: usize,
    /// How far down the text it starts.
    pub(super) top: f64,
    lines: usize,
    height: f64,
    reach: f32,
    pub(super) laid: Option<Box<LaidBlock>>,
}

impl Block {
    fn new(start: usize, extent: Extent) -> Self {
        Self {
            start,
            extent,
            first_line: 0,
            top: 0.0,
            lines: 0,
            height: 0.0,
            reach: 0.0,
            laid: None,
        }
    }

    /// Its bytes in the text.
    pub(super) fn text(&self) -> Range<usize> {
        self.start..self.start + self.extent.len
    }

    /// Its lines among the text's.
    pub(super) fn lines(&self) -> Range<usize> {
        self.first_line..self.first_line + self.lines
    }

    /// How far down the text it ends.
    pub(super) fn bottom(&self) -> f64 {
        self.top + self.height
    }

    /// How far right its widest line reaches.
    pub(super) fn reach(&self) -> f32 {
        self.reach
    }

    /// Takes `layout`, of this block's text, in place of the one it had. The
    /// empty line that the break a block ends in opens is the next block's
    /// first, so only the text's `last` block keeps it.
    pub(super) fn take(&mut self, mut layout: ParagraphLayout, last: bool) {
        layout.leave_last_line_out(!last);
        self.measure(&layout);
        self.laid = Some(Box::new(LaidBlock::new(layout)));
    }

    /// Takes the layout it has to `widths`, where its shaping tells the lines they
    /// have. `false` where it is to be laid out, from that layout if there is one.
    /// Lines that a box places are owed [`place_read_lines`](Self::place_read_lines)
    /// once how wide the box is has been settled.
    pub(super) fn move_to_widths(&mut self, (least, most): Widths, last: bool) -> bool {
        // Taken for the time of it: a panic leaves no half of a move to be read.
        let Some(mut laid) = self.laid.take() else {
            return false;
        };
        let moved = laid.layout.move_to_box(least, most, None);
        if moved == ReflowOutcome::Lines {
            laid.lines_moved();
            laid.layout.leave_last_line_out(!last);
            if !laid.layout.is_placed_in_box() {
                laid.layout.place_read_lines();
            }
            self.measure(&laid.layout);
        }
        self.laid = Some(laid);
        moved != ReflowOutcome::Unknown
    }

    /// Places the lines it moved to, where the ones before were read.
    pub(super) fn place_read_lines(&mut self) {
        // Taken as `move_to_widths` takes it.
        if let Some(mut laid) = self.laid.take() {
            laid.layout.place_read_lines();
            self.laid = Some(laid);
        }
    }

    fn measure(&mut self, layout: &ParagraphLayout) {
        self.lines = layout.kept();
        self.height = layout.metrics().height;
        self.reach = layout.reach();
    }
}

/// The blocks of one text, in order: one at least. No two neighbours fit in one
/// (see [`Extent::fits`]), so there are fewer than twice as many as in a text freshly
/// cut.
#[derive(Debug)]
pub(super) struct Blocks {
    entries: Vec<Block>,
    /// Earliest block index whose line/vertical placement may have shifted since the last [`Self::place`].
    dirty_from: usize,
    /// Half-open block range covering every block inserted by edits since the last full/partial layout.
    unlaid: Range<usize>,
    /// Maximum `reach` among blocks spliced out since the last committed layout.
    dropped_reach: f32,
}

impl Blocks {
    pub(super) fn of(text: &str) -> Self {
        let mut start = 0;
        let mut entries: Vec<Block> = cut(text)
            .map(|extent| {
                let block = Block::new(start, extent);
                start += extent.len;
                block
            })
            .collect();
        if entries.is_empty() {
            entries.push(Block::new(0, Extent::default()));
        }
        let len = entries.len();
        Self {
            entries,
            dirty_from: 0,
            unlaid: 0..len,
            dropped_reach: 0.0,
        }
    }

    pub(super) fn all(&self) -> &[Block] {
        &self.entries
    }

    pub(super) fn all_mut(&mut self) -> &mut [Block] {
        &mut self.entries
    }

    pub(super) fn unlaid_range(&self) -> Range<usize> {
        self.unlaid.clone()
    }

    pub(super) fn dropped_reach(&self) -> f32 {
        self.dropped_reach
    }

    pub(super) fn note_dirty_from(&mut self, index: usize) {
        self.dirty_from = self.dirty_from.min(index);
    }

    pub(super) fn mark_all_dirty(&mut self) {
        self.dirty_from = 0;
        self.unlaid = 0..self.entries.len();
        self.dropped_reach = f32::INFINITY;
    }

    /// Cuts again what `edit`, which made `text` of the text these are the blocks
    /// of, touched. Every other block keeps its layout. Returns a layout that is
    /// gone, for its buffers.
    pub(super) fn edit(&mut self, text: &str, edit: &TextEdit) -> Option<ParagraphLayout> {
        let TextEdit {
            removed, inserted, ..
        } = edit;
        let edit_end = removed.start + inserted;
        let mut first = self.holding(removed.start);
        // What the edit puts first may go on with the break the block before ends
        // in: a LF after a CR.
        if !starts_paragraph(text, self.entries[first].start) {
            first -= 1;
        }
        // A block that starts where the edit ends is touched only if no paragraph
        // starts there any more. The empty block of an empty text always is: it
        // stands for text only while there is none.
        let mut end = self.holding(removed.end);
        if self.entries[end].start != removed.end
            || self.entries[end].extent.len == 0
            || !starts_paragraph(text, edit_end)
        {
            end += 1;
        }
        let from = self.entries[first].start;
        let to = self.entries[first..end]
            .last()
            .map_or(from, |block| block.text().end);
        let to = to - removed.len() + inserted;

        // Two neighbours that one block can hold become one, so edits leave no
        // trail of small blocks.
        let mut blocks: SmallVec<[Extent; 4]> = cut(&text[from..to]).collect();
        let before = first.checked_sub(1).map(|index| self.entries[index].extent);
        let after = self.entries.get(end).map(|block| block.extent);
        if let (Some(before), Some(head)) = (before, blocks.first_mut())
            && before.and(*head).fits()
        {
            *head = before.and(*head);
            first -= 1;
        }
        if let (Some(after), Some(tail)) = (after, blocks.last_mut())
            && tail.and(after).fits()
        {
            *tail = tail.and(after);
            end += 1;
        }
        if let (Some(before), Some(after), true) = (before, after, blocks.is_empty())
            && before.and(after).fits()
        {
            blocks.push(before.and(after));
            first -= 1;
            end += 1;
        }
        if text.is_empty() {
            blocks.push(Extent::default());
        }

        let mut start = self.entries[first].start;
        let count = blocks.len();
        let old_count = end - first;
        self.dirty_from = self.dirty_from.min(first);
        self.unlaid = if self.unlaid.is_empty() {
            first..first + count
        } else {
            let new_start = first.min(self.unlaid.start);
            let rebased_end = if self.unlaid.end <= end {
                first + count
            } else {
                self.unlaid.end + count - old_count
            };
            new_start..(first + count).max(rebased_end)
        };

        let blocks = blocks.into_iter().map(|extent| {
            let block = Block::new(start, extent);
            start += extent.len;
            block
        });
        let mut dropped_reach = self.dropped_reach;
        let dropped = self
            .entries
            .splice(first..end, blocks)
            .inspect(|block| {
                dropped_reach = dropped_reach.max(block.reach);
            })
            .filter_map(|block| block.laid)
            .last();
        self.dropped_reach = dropped_reach;
        for block in &mut self.entries[first + count..] {
            block.start = block.start - removed.len() + inserted;
        }
        // A block that has become the last has its empty line back.
        let last_index = self.entries.len() - 1;
        if let Some(last) = self.entries.last_mut()
            && let Some(laid) = &mut last.laid
            && laid.layout.leave_last_line_out(false)
        {
            laid.lines_moved();
            last.lines = laid.layout.kept();
            last.height = laid.layout.metrics().height;
            self.dirty_from = self.dirty_from.min(last_index);
        }
        dropped.map(|laid| laid.layout)
    }

    /// Sets where every dirty block lies among the lines and down the text, and marks
    /// the block roster clean for subsequent incremental edits.
    pub(super) fn place(&mut self) {
        let len = self.entries.len();
        let from = self.dirty_from.min(len);
        let (mut line, mut top) = if from == 0 {
            (0, 0.0)
        } else {
            let prev = &self.entries[from - 1];
            (prev.first_line + prev.lines, prev.bottom())
        };
        for block in &mut self.entries[from..] {
            (block.first_line, block.top) = (line, top);
            line += block.lines;
            top = block.bottom();
        }
        self.dirty_from = len;
        self.unlaid = 0..0;
        self.dropped_reach = 0.0;
    }

    /// Forgets what `style`'s blocks paint besides their glyphs, for another
    /// style that shapes alike.
    pub(super) fn repaint(&mut self) {
        for laid in self
            .entries
            .iter_mut()
            .filter_map(|block| block.laid.as_mut())
        {
            laid.decor = OnceLock::new();
        }
    }

    /// The index of the block that holds the text from byte `offset` on: at a
    /// cut the one after it.
    pub(super) fn holding(&self, offset: usize) -> usize {
        self.entries
            .partition_point(|block| block.start <= offset)
            .saturating_sub(1)
    }

    /// The index of the block that holds line `line`, `None` past the last one.
    pub(super) fn holding_line(&self, line: usize) -> Option<usize> {
        let index = self
            .entries
            .partition_point(|block| block.lines().end <= line);
        (index < self.entries.len()).then_some(index)
    }

    /// The index of the block at `y` down the text: the first above it and the
    /// last below.
    pub(super) fn at(&self, y: f64) -> usize {
        self.entries
            .partition_point(|block| y >= block.bottom() || y.is_nan())
            .min(self.entries.len() - 1)
    }

    /// The first block that reaches below `top` and the one after the last that
    /// starts above `bottom`: in that order, or the other way round where none
    /// does both.
    pub(super) fn reaching(&self, top: f64, bottom: f64) -> (usize, usize) {
        (
            self.entries.partition_point(|block| block.bottom() <= top),
            self.entries.partition_point(|block| block.top < bottom),
        )
    }

    /// The box around the whole text, every block of which is laid out: from the left of its
    /// leftmost line to the right of its rightmost, and as tall as all of them. `None` where it
    /// shows nothing.
    pub(super) fn box_of_text(&self) -> Option<Rect<f64>> {
        let sides = self
            .entries
            .iter()
            .filter_map(|block| block.laid.as_ref()?.sides());
        let (left, right) = sides.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
        let bottom = self.entries.last().map_or(0.0, Block::bottom);
        Some(Rect::from_ltrb(left, 0.0, right, bottom))
    }
}
