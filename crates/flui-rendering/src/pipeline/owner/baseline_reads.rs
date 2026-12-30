//! The baselines a parent's layout read across a relayout boundary
//! (ADR-0433 §2).
//!
//! A layout mark stops at the first relayout boundary, so a box whose
//! baseline moves at an unchanged size relays out alone, and the parent that
//! aligned on the old line keeps it. Each read that entered a boundary (the
//! box asked, or a box below it whose line its own is taken from) is recorded
//! here: the box asked and the line the reader saw.
//! The pipeline climbs from each relayout root it lays out to the recorded
//! boxes whose line may be that of the root, and at the end of the batch reads
//! again the line of each, once however many roots lie below it. A line that
//! moved, or one read over a layout builder that had not run
//! ([`ReadLine::Unbuilt`]), marks the box's parent. A read that entered no
//! boundary records nothing, since a mark of any box it entered walks up to the
//! reader.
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
use smallvec::SmallVec;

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

/// What a reader saw of one box: 24 bytes, as a page of text keeps one for most of its lines.
#[derive(Debug, Default)]
struct Seen {
    /// The distance of a [`Saw::Line`], as `f64` bits; one slot per [`TextBaseline`].
    lines: [u64; 2],
    kinds: [Saw; 2],
    /// Whether the box is in [`BaselineReads::to_compare`].
    is_to_compare: bool,
}

const _: () = assert!(size_of::<Seen>() == 24);

/// [`ReadLine`] without its distance, or no read.
#[derive(Debug, Clone, Copy, Default)]
enum Saw {
    #[default]
    Nothing,
    Line,
    Absent,
    Refused,
    Unbuilt,
}

impl Seen {
    fn see(&mut self, baseline: TextBaseline, line: ReadLine) {
        let at = slot(baseline);
        self.kinds[at] = match line {
            ReadLine::Line(bits) => {
                self.lines[at] = bits;
                Saw::Line
            }
            ReadLine::Absent => Saw::Absent,
            ReadLine::Refused => Saw::Refused,
            ReadLine::Unbuilt => Saw::Unbuilt,
        };
    }

    /// The line last seen of this kind; `None` where nobody read one.
    const fn line(&self, baseline: TextBaseline) -> Option<ReadLine> {
        let at = slot(baseline);
        Some(match self.kinds[at] {
            Saw::Nothing => return None,
            Saw::Line => ReadLine::Line(self.lines[at]),
            Saw::Absent => ReadLine::Absent,
            Saw::Refused => ReadLine::Refused,
            Saw::Unbuilt => ReadLine::Unbuilt,
        })
    }
}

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
    seen: RefCell<FxHashMap<RenderId, Seen>>,
    /// The recorded boxes with a root laid out below them since their last
    /// comparison, each once. One whose record went since is passed over. A batch seldom has more
    /// than one.
    to_compare: SmallVec<[RenderId; 4]>,
}

impl BaselineReads {
    /// Records a read across a boundary when the walk makes it; a later such
    /// read of the same box and kind replaces an earlier one. A box already
    /// recorded keeps its entry, so a walk over a settled tree allocates
    /// nothing here.
    pub(super) fn record(&self, read: BaselineRead) {
        let mut seen = self.seen.borrow_mut();
        (seen.entry(read.asked).or_default()).see(read.baseline, read.line);
    }

    /// A root was laid out whose line may be that of `asked`: a recorded box is
    /// compared by the next [`Self::take_moved`].
    pub(super) fn compare_later(&mut self, asked: RenderId) {
        if let Some(seen) = self.seen.get_mut().get_mut(&asked)
            && !std::mem::replace(&mut seen.is_to_compare, true)
        {
            self.to_compare.push(asked);
        }
    }

    /// Whether no read is recorded, so that no line is to be compared.
    pub(super) fn is_empty(&mut self) -> bool {
        self.seen.get_mut().is_empty()
    }

    /// Whether [`Self::take_moved`] has a box to compare.
    pub(super) fn has_to_compare(&self) -> bool {
        !self.to_compare.is_empty()
    }

    /// Compares each box noted by [`Self::compare_later`], and takes the record
    /// of one when `line_now` answers any kind its reader saw with another line:
    /// `moved` is left with those, whose readers are then to be marked.
    /// `line_now` runs once per kind seen of a box, and does not unwind.
    pub(super) fn take_moved(
        &mut self,
        moved: &mut Vec<RenderId>,
        mut line_now: impl FnMut(RenderId, TextBaseline) -> ReadLine,
    ) {
        let all = self.seen.get_mut();
        for asked in self.to_compare.drain(..) {
            let Some(seen) = all.get_mut(&asked) else {
                continue;
            };
            seen.is_to_compare = false;
            let has_moved = KINDS.into_iter().any(|baseline| {
                seen.line(baseline)
                    .is_some_and(|line| line != line_now(asked, baseline))
            });
            if has_moved {
                all.remove(&asked);
                moved.push(asked);
            }
        }
    }

    /// Drops the records of removed nodes. Ids are generational, so a stale
    /// record never aliases a new node; this keeps the map from growing
    /// across tree churn.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(self.seen.get_mut(), removed, |_, _| {});
    }

    /// Takes the records of a subtree that leaves its place, for
    /// [`Self::restore`]. Those of its `roots` are dropped: their readers are
    /// the parents it leaves.
    pub(super) fn take(&mut self, moved: &SlotSet<RenderId>, roots: &[RenderId]) -> KeptReads {
        let mut kept = Vec::new();
        evict_records(self.seen.get_mut(), moved, |id, seen| {
            if !roots.contains(&id) {
                kept.push((id, seen));
            }
        });
        KeptReads(kept)
    }

    /// Puts back what [`Self::take`] took, as the subtree is attached again. A
    /// box that waited for its comparison waits for the next one.
    pub(super) fn restore(&mut self, kept: KeptReads) {
        let seen = self.seen.get_mut();
        for (id, record) in kept.0 {
            if record.is_to_compare {
                self.to_compare.push(id);
            }
            seen.insert(id, record);
        }
    }
}

/// The records of a detached subtree, which nothing reads until it is attached.
#[derive(Debug, Default)]
pub(super) struct KeptReads(Vec<(RenderId, Seen)>);

impl KeptReads {
    /// Takes the records of a part that goes elsewhere, without those of its `roots`.
    pub(super) fn split_off(&mut self, part: &SlotSet<RenderId>, roots: &[RenderId]) -> Self {
        let mut split = Vec::new();
        for (id, seen) in self.0.extract_if(.., |(id, _)| part.contains(*id)) {
            if !roots.contains(&id) {
                split.push((id, seen));
            }
        }
        Self(split)
    }
}
