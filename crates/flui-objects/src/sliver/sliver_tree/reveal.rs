//! The blocks of rows a tree sliver reveals or hides while a node expands or collapses, and
//! where they put every row.
//!
//! A block is the range of rows of one node's visible descendants, and one value in `0..=1`
//! decides it: the fraction of its rows' extent it shows. At 0 the block takes no room, at 1
//! all of it. The rows of a block slide as one piece from under the row above it and are cut
//! to the part the block has uncovered; the rows after the block follow its trailing edge. A
//! block inside another is cut by both. A block is addressed by its rows, never by a parent
//! index, so the block under row 0 starts at row 1 like any other.
//!
//! # The arithmetic
//!
//! For a block `R` over rows `start..end`, with fraction `t`:
//!
//! - its own extent `I` is the sum of the stored extents of its rows, and its content extent
//!   is `E = I - H(c)` summed over the blocks `c` directly inside it, where `H(c)` is
//!   everything `c` and the blocks inside `c` hide;
//! - it hides `h = (1 - t) E` itself, and `H(R) = h + Σ H(c)`;
//! - a row moves up by the `h` of every block that starts at or before it, so it starts at
//!   `offset_of(row) - Σ h`;
//! - the block uncovers `[c0, c0 + t E)`, where `c0` is where its first row would start were
//!   the block not sliding: `offset_of(start)` less the `h` of every block ordered before it
//!   (those that start before it, and those that start with it and enclose it).
//!
//! Every value is a sum over at most [`MAX_TREE_REVEALS`] blocks beside one offset query of
//! the index, so a row's place costs `O(log n + R)`.

use flui_foundation::ShortSort as _;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use flui_animation::Animation;
use flui_rendering::virtualization::{ScrollWindow, Virtualizer};

use crate::sliver::answer_settlement::LaidRows;
use crate::sliver::virtualized_band::{point, stored_extent};

/// The most blocks a tree sliver animates at once. A list of reveals longer than this keeps
/// its first `MAX_TREE_REVEALS` and lays the rest out as shown whole; the widget that owns
/// the animations finishes its oldest one before it starts one past the limit.
pub const MAX_TREE_REVEALS: usize = 32;

/// One block of rows that reveals or hides as its node expands or collapses: the rows of the
/// node's visible descendants, and the animation whose value is the fraction of their extent
/// the block shows.
///
/// The render object reads the animation's value when it changes, never during a frame walk,
/// and keeps it in `0..=1`; a value that is not finite keeps the last one it admitted.
#[derive(Clone)]
pub struct TreeReveal {
    rows: Range<usize>,
    progress: Rc<dyn Animation<f64>>,
}

impl TreeReveal {
    /// The block over `rows`, showing the fraction `progress` gives.
    #[must_use]
    pub fn new(rows: Range<usize>, progress: Rc<dyn Animation<f64>>) -> Self {
        Self { rows, progress }
    }

    /// The rows the block covers, in the revision the reveal is handed over with.
    #[must_use]
    pub fn rows(&self) -> Range<usize> {
        self.rows.clone()
    }

    /// The animation of the fraction the block shows.
    #[must_use]
    pub fn progress(&self) -> &Rc<dyn Animation<f64>> {
        &self.progress
    }

    /// Whether `other` covers the same rows with the same animation, compared by identity.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.rows == other.rows && Rc::ptr_eq(&self.progress, &other.progress)
    }
}

impl fmt::Debug for TreeReveal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeReveal")
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

/// One block as laid out: its rows and the region it uncovers.
#[derive(Clone, Copy, Debug)]
struct Block {
    start: usize,
    end: usize,
    /// `c0`: where the uncovered region starts.
    uncovered_start: f64,
    /// `t E`: how long the uncovered region is.
    uncovered: f64,
}

/// Where one row lies: where it starts, and the region the blocks that hold it uncover.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowPlace {
    /// Where the row starts along the sliver, in logical pixels.
    pub(super) start: f64,
    /// The row's extent.
    pub(super) extent: f64,
    /// The region the blocks holding the row uncover, `start..end`; `None` outside every
    /// block.
    pub(super) clip: Option<(f64, f64)>,
}

impl RowPlace {
    /// The part of the row the clip leaves, `start..end`; empty when the clip hides it whole.
    pub(super) fn visible(&self) -> (f64, f64) {
        let end = self.start + self.extent;
        match self.clip {
            None => (self.start, end),
            Some((from, to)) => {
                let visible_start = self.start.max(from);
                (visible_start, end.min(to).max(visible_start))
            }
        }
    }

    /// Whether the clip hides the whole row.
    pub(super) fn hidden(&self) -> bool {
        let (start, end) = self.visible();
        end <= start && self.extent > 0.0
    }
}

/// Where the blocks of one layout put the rows of an offset index (see the module
/// documentation).
#[derive(Debug, Default)]
pub(super) struct RevealMap {
    /// Ordered by start, then by end from the longest: a block comes after every block that
    /// encloses it.
    blocks: Vec<Block>,
    /// `hidden_before[k]` is the sum of what `blocks[..k]` hide themselves (`h`).
    hidden_before: Vec<f64>,
}

impl RevealMap {
    /// The map of `reveals`, each a range of rows and the fraction it shows, over the extents
    /// `virtualizer` holds now.
    ///
    /// A reveal that covers no row, reaches past the index or crosses the edge of another
    /// without nesting in it is left out, and its rows are laid out as shown whole: blocks
    /// are the descendants of nodes, which nest or are apart.
    pub(super) fn new(reveals: &[(Range<usize>, f64)], virtualizer: &Virtualizer) -> Self {
        if reveals.is_empty() {
            return Self {
                blocks: Vec::new(),
                hidden_before: Vec::new(),
            };
        }
        let len = virtualizer.len();
        let mut ordered: smallvec::SmallVec<[(Range<usize>, f64); 8]> = reveals
            .iter()
            .filter(|(rows, _)| rows.start < rows.end && rows.end <= len)
            .map(|(rows, shown)| (rows.clone(), shown.clamp(0.0, 1.0)))
            .collect();
        if ordered.is_empty() {
            return Self {
                blocks: Vec::new(),
                hidden_before: Vec::new(),
            };
        }
        ordered.sort_short_by(|(a, _), (b, _)| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));

        // The enclosing block of each kept one, by its position among the kept.
        type KeptReveal = (Range<usize>, f64, Option<usize>);
        let mut kept: smallvec::SmallVec<[KeptReveal; 8]> =
            smallvec::SmallVec::with_capacity(ordered.len());
        let mut open: smallvec::SmallVec<[usize; 8]> = smallvec::SmallVec::new();
        for (rows, shown) in ordered {
            while open
                .last()
                .is_some_and(|&top| kept[top].0.end <= rows.start)
            {
                open.pop();
            }
            if let Some(&top) = open.last() {
                let enclosing = &kept[top].0;
                if rows.end > enclosing.end || rows == *enclosing {
                    tracing::debug!(
                        ?rows,
                        ?enclosing,
                        "a tree reveal crosses or repeats another; its rows are shown whole"
                    );
                    continue;
                }
            }
            kept.push((rows, shown, open.last().copied()));
            open.push(kept.len() - 1);
        }

        // Inner blocks first: each adds what it hides in all to its enclosing block.
        let mut nested_hidden: smallvec::SmallVec<[f64; 8]> =
            smallvec::smallvec![0.0_f64; kept.len()];
        let mut hidden: smallvec::SmallVec<[f64; 8]> = smallvec::smallvec![0.0_f64; kept.len()];
        let mut content: smallvec::SmallVec<[f64; 8]> = smallvec::smallvec![0.0_f64; kept.len()];
        for k in (0..kept.len()).rev() {
            let (rows, shown, enclosing) = &kept[k];
            let own = virtualizer.offset_of(rows.end) - virtualizer.offset_of(rows.start);
            let extent = (own - nested_hidden[k]).max(0.0);
            hidden[k] = (1.0 - shown) * extent;
            content[k] = extent;
            if let Some(enclosing) = enclosing {
                nested_hidden[*enclosing] += hidden[k] + nested_hidden[k];
            }
        }

        let mut hidden_before = Vec::with_capacity(kept.len() + 1);
        let mut sum = 0.0;
        hidden_before.push(sum);
        let mut blocks = Vec::with_capacity(kept.len());
        for (k, (rows, shown, _)) in kept.iter().enumerate() {
            blocks.push(Block {
                start: rows.start,
                end: rows.end,
                uncovered_start: virtualizer.offset_of(rows.start) - sum,
                uncovered: shown * content[k],
            });
            sum += hidden[k];
            hidden_before.push(sum);
        }
        Self {
            blocks,
            hidden_before,
        }
    }

    /// Whether no block moves any row.
    fn is_identity(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The sum of `h` over the blocks that start at or before `row`.
    fn shift(&self, row: usize) -> f64 {
        if self.blocks.is_empty() {
            return 0.0;
        }
        let through = self.blocks.partition_point(|block| block.start <= row);
        self.hidden_before[through]
    }

    /// Where row `row` of `virtualizer` lies.
    ///
    /// Complexity: `O(log n + R)`.
    pub(super) fn row(&self, virtualizer: &Virtualizer, row: usize) -> RowPlace {
        let extent = stored_extent(virtualizer, row);
        let start = virtualizer.offset_of(row) - self.shift(row);
        let mut clip: Option<(f64, f64)> = None;
        for block in &self.blocks {
            if block.start > row {
                break;
            }
            if row < block.end {
                let region = (
                    block.uncovered_start,
                    block.uncovered_start + block.uncovered,
                );
                clip = Some(match clip {
                    None => region,
                    Some((from, to)) => (from.max(region.0), to.min(region.1)),
                });
            }
        }
        RowPlace {
            start,
            extent,
            clip,
        }
    }

    /// The extent of every row as laid out: the index's total less what the blocks hide.
    pub(super) fn total(&self, virtualizer: &Virtualizer) -> f64 {
        virtualizer.total_extent().value() - self.hidden_before.last().copied().unwrap_or(0.0)
    }

    /// The first row in `index..last` not hidden whole by a reveal clip, or `last`.
    ///
    /// Complexity: `O((log n + R) log n)` when crossing a hidden run, `O(1)` when no reveal
    /// is active.
    pub(super) fn next_visible(
        &self,
        virtualizer: &Virtualizer,
        mut index: usize,
        last: usize,
    ) -> usize {
        if self.is_identity() || index >= last {
            return index.min(last);
        }
        while index < last {
            let place = self.row(virtualizer, index);
            if !place.hidden() {
                return index;
            }
            let pos = place.visible().1;
            let (mut low, mut high) = (index + 1, last);
            while low < high {
                let middle = low + (high - low) / 2;
                if self.row(virtualizer, middle).visible().1 > pos {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            index = low;
        }
        last
    }

    /// The last row in `first..index` not hidden whole by a reveal clip.
    ///
    /// Complexity: `O((log n + R) log n)` when crossing a hidden run, `O(1)` when no reveal
    /// is active.
    pub(super) fn previous_visible(
        &self,
        virtualizer: &Virtualizer,
        mut index: usize,
        first: usize,
    ) -> Option<usize> {
        if index <= first {
            return None;
        }
        if self.is_identity() {
            return Some(index - 1);
        }
        while index > first {
            let before = index - 1;
            let place = self.row(virtualizer, before);
            if !place.hidden() {
                return Some(before);
            }
            let pos = place.visible().0;
            let (mut low, mut high) = (first, before);
            while low < high {
                let middle = low + (high - low) / 2;
                if self.row(virtualizer, middle).visible().0 < pos {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            index = low;
        }
        None
    }

    /// The offset in the index that lies where the rows as laid out reach `position`: inside
    /// the first row whose visible part ends after `position`, as far into it as `position`
    /// lies past its start. Before the first row it is `position`; past the last it is the
    /// index's total plus how far `position` lies past the rows' end.
    ///
    /// Complexity: `O((log n + R) log n)`.
    pub(super) fn index_offset_at(&self, virtualizer: &Virtualizer, position: f64) -> f64 {
        if self.is_identity() || position <= 0.0 || !position.is_finite() {
            return position;
        }
        let len = virtualizer.len();
        // The visible parts of the rows follow one another in row order, so the first row
        // whose visible part ends past `position` is found by bisection.
        let (mut low, mut high) = (0, len);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.row(virtualizer, middle).visible().1 > position {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        if low == len {
            let total = virtualizer.total_extent().value();
            return total + (position - self.total(virtualizer)).max(0.0);
        }
        let place = self.row(virtualizer, low);
        let row_start = virtualizer.offset_of(low);
        (row_start + (position - place.start)).clamp(row_start, row_start + place.extent)
    }

    /// The window of the index whose rows cover `window`, a window over the rows as laid out.
    pub(super) fn index_window(
        &self,
        virtualizer: &Virtualizer,
        window: &ScrollWindow,
    ) -> ScrollWindow {
        if self.is_identity() {
            return *window;
        }
        let at = |position: f64| self.index_offset_at(virtualizer, position);
        let paint_end = window.offset + window.main_extent;
        let offset = at(window.offset);
        let leading = at(window.offset - window.cache_before);
        let end = at(paint_end);
        let trailing = at(paint_end + window.cache_after);
        ScrollWindow::new(offset, span(offset, end))
            .with_cache_before(span(leading, offset))
            .with_cache_after(span(end, trailing))
    }
}

/// How far `to` lies past `from`, never negative, and unbounded when `to` is.
fn span(from: f64, to: f64) -> f64 {
    if to.is_infinite() {
        f64::INFINITY
    } else {
        (to - from).max(0.0)
    }
}

/// A tree's rows as one layout places them: the rows of an offset index, moved by the blocks
/// of a [`RevealMap`] built over the extents that index holds.
pub(super) struct RevealedRows<'a> {
    pub(super) map: &'a RevealMap,
    pub(super) virtualizer: &'a Virtualizer,
}

impl LaidRows for RevealedRows<'_> {
    fn len(&self) -> usize {
        self.virtualizer.len()
    }

    fn start(&self, row: usize) -> f64 {
        self.map.row(self.virtualizer, row).start
    }

    fn total(&self) -> f64 {
        self.map.total(self.virtualizer)
    }

    fn row_at(&self, position: f64) -> usize {
        let index_offset = self.map.index_offset_at(self.virtualizer, position);
        self.virtualizer.query(&point(index_offset)).first
    }

    fn shown_first(&self, row: usize) -> (f64, f64) {
        let visible_end = |row: usize| self.map.row(self.virtualizer, row).visible().1;
        (
            row.checked_sub(1).map_or(0.0, visible_end),
            visible_end(row),
        )
    }
}
