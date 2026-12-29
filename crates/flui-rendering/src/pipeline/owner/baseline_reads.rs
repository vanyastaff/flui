//! The baselines a parent's layout read across a relayout boundary
//! (ADR-0433 §2).
//!
//! A layout mark stops at the first relayout boundary, so a box whose
//! baseline moves at an unchanged size relays out alone, and the parent that
//! aligned on the old line keeps it. Each read whose chain (the box asked and
//! the boxes below it that forward their only child's baseline) holds a
//! boundary is recorded here: the box asked and the line the reader saw.
//! After a relayout root's walk, the pipeline reads again the line of each
//! recorded box on the root's forwarding chain, and a line that moved, or one
//! read over a layout builder that had not run ([`ReadLine::Unbuilt`]), marks
//! the box's parent. A read whose chain holds no boundary records nothing,
//! since any mark on that chain already walks up to the reader.
//!
//! The record is what the reader saw, not a copy of the box's state: each
//! read across a boundary writes it, and it is taken when it marks the
//! reader, whose layout reads again. A record can outlive what its reader
//! last saw: a reader that stopped reading, or whose read no longer crosses
//! a boundary. Either costs at most one layout of that reader, since a box
//! on the chain can be a relayout root again only once its chain crosses a
//! boundary, which takes a layout of the reader that reads again.

use std::cell::RefCell;

use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;

use super::eviction::evict_records;
use super::subtree_arena::ChainLine;
use crate::traits::TextBaseline;

/// A line as a read answered it, compared by its bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadLine {
    /// The composed distance from the top of the box asked, as `f64` bits.
    Line(u64),
    /// The box has no line of this kind.
    Absent,
    /// The read failed or panicked. It equals no line, so a box that stops
    /// answering marks its reader, whose layout then meets the failure
    /// itself.
    Refused,
    /// The chain holds a layout builder that was not built, so the line it
    /// answers is not the one to align on. It equals every other answer as
    /// little as [`Self::Refused`] does: the build marks the reader, whose
    /// pass was provisional, whether or not the line moved.
    Unbuilt,
}

impl ReadLine {
    /// The line `read` answers.
    pub(super) fn of(read: &ChainLine) -> Self {
        if read.holds_unbuilt {
            return Self::Unbuilt;
        }
        match read.line {
            Ok(Some(line)) => Self::Line(line.to_bits()),
            Ok(None) => Self::Absent,
            Err(_) => Self::Refused,
        }
    }
}

/// The lines a reader saw of one box, one slot per [`TextBaseline`]; a kind
/// nobody read is `None`.
type SeenLines = [Option<ReadLine>; 2];

const fn slot(baseline: TextBaseline) -> usize {
    match baseline {
        TextBaseline::Alphabetic => 0,
        TextBaseline::Ideographic => 1,
    }
}

const KINDS: [TextBaseline; 2] = [TextBaseline::Alphabetic, TextBaseline::Ideographic];

/// One layout read of a box's baseline, as a walk records it.
#[derive(Debug, Clone, Copy)]
pub(super) struct BaselineRead {
    /// The box the reader asked.
    pub(super) asked: RenderId,
    /// The kind of line it asked for.
    pub(super) baseline: TextBaseline,
    /// What the read answered.
    pub(super) line: ReadLine,
}

/// The lines parents' layouts read across a relayout boundary, by the box
/// asked.
///
/// A layout walk shares the owner and records through `&self`; the map's
/// cell is borrowed only inside [`Self::record`], which runs no user code,
/// and every other method takes `&mut self` and reads it without a borrow.
#[derive(Debug, Default)]
pub(super) struct BaselineReads {
    seen: RefCell<FxHashMap<RenderId, SeenLines>>,
}

impl BaselineReads {
    /// Records a read across a boundary when the walk makes it; a later such
    /// read of the same box and kind replaces an earlier one. A box already
    /// recorded keeps its entry, so a walk over a settled tree allocates
    /// nothing here.
    pub(super) fn record(&self, read: BaselineRead) {
        self.seen.borrow_mut().entry(read.asked).or_default()[slot(read.baseline)] =
            Some(read.line);
    }

    /// Whether a read is recorded for `asked`.
    pub(super) fn is_recorded(&mut self, asked: RenderId) -> bool {
        self.seen.get_mut().contains_key(&asked)
    }

    /// Takes the record of `asked` when `line_now` answers any kind its
    /// reader saw with another line, and returns whether it did: the reader
    /// is then to be marked. `line_now` runs once per kind seen.
    pub(super) fn take_if_moved(
        &mut self,
        asked: RenderId,
        mut line_now: impl FnMut(TextBaseline) -> ReadLine,
    ) -> bool {
        let seen = self.seen.get_mut();
        let Some(lines) = seen.get(&asked) else {
            return false;
        };
        let moved = KINDS
            .into_iter()
            .any(|baseline| lines[slot(baseline)].is_some_and(|line| line != line_now(baseline)));
        if moved {
            seen.remove(&asked);
        }
        moved
    }

    /// Drops the records of removed or relocated nodes. Ids are generational,
    /// so a stale record never aliases a new node; this keeps the map from
    /// growing across tree churn.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(self.seen.get_mut(), removed, |_, _| {});
    }
}
