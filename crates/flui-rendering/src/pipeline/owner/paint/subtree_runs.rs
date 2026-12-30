//! Where the subtree of a child lies in its boundary's content, so that the next repaint of the
//! boundary takes a clean one from there without walking it (ADR-0617).
//!
//! A child under a clip that owes no paint work, is painted where it was and whose reach still
//! stands draws what it drew: the flags say so of the child and, since each mark walks up through
//! its ancestors, of everything below it. When all it drew are chunks they are the same entries
//! again, and the repaint appends those of the content it replaces. Everything else is walked: a
//! subtree with an effect or the slot of a boundary in it, one whose paint panicked or read its
//! anchor, a child this list does not hold.
//!
//! A content has a list only where the repaint before it met such children. A first paint, a
//! scroll, a resize and a single change after them file nothing and allocate nothing.

use flui_foundation::RenderId;
use rustc_hash::FxHashMap;

/// What the walk of one child's subtree left in the content of its boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SubtreeRun {
    pub(super) child: RenderId,
    /// The position of its first entry.
    pub(super) start: u32,
    /// How many entries it has. `None` where they do not say what a walk of the child would, and the
    /// subtree is walked each time.
    pub(super) chunks: Option<u32>,
    /// How many runs right before this one are of children inside the subtree.
    pub(super) inside: u32,
}

// One for each child under a clip that shows and has siblings.
const _: () = assert!(size_of::<SubtreeRun>() <= 24);

/// The runs of a content, in the order the walks of the children ended.
///
/// Committed with the content it describes, so no run names an entry of another
/// one, and what a clip leaves out of the content leaves the list with it.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct SubtreeRuns {
    /// Empty where the content files none.
    list: Vec<SubtreeRun>,
    files: bool,
    /// How many runs the content has, filed or not. u32 to usize widens on every target FLUI builds for.
    counted: u32,
    /// Whether the paint of the content met a child that stood as it was.
    met_standing: bool,
}

/// The runs of the contents that have something to say, by boundary and `None` for the frame node.
pub(in crate::pipeline::owner) type RunsOfContents = FxHashMap<Option<RenderId>, SubtreeRuns>;

impl SubtreeRuns {
    /// The runs of a content that replaces the one `previous` is of, in the list `room` gives.
    pub(super) fn after(previous: Option<&Self>, room: impl FnOnce() -> Vec<SubtreeRun>) -> Self {
        let Some(expected) = previous
            .filter(|previous| previous.met_standing)
            .map(|previous| previous.counted)
        else {
            return Self::default();
        };
        let mut list = room();
        debug_assert!(list.is_empty(), "BUG: the room of a list is empty");
        list.reserve_exact(expected as usize);
        Self {
            list,
            files: true,
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, run: SubtreeRun) {
        self.counted += 1;
        if self.files {
            self.list.push(run);
        }
    }

    /// Whether the next repaint of the content learns nothing here: it files no run and takes none.
    pub(super) fn says_nothing(&self) -> bool {
        !self.met_standing && self.list.is_empty()
    }

    /// How many runs the content has so far.
    pub(super) fn len(&self) -> u32 {
        self.counted
    }

    /// Drops every run after the first `len`: those of a subtree the content does not keep.
    pub(super) fn truncate(&mut self, len: u32) {
        self.counted = self.counted.min(len);
        self.list.truncate(len as usize);
    }

    /// Notes that a child stood as it was, whether its entries could be taken or not: the next
    /// content files its runs.
    pub(super) fn meet_standing(&mut self) {
        self.met_standing = true;
    }

    /// The run of `child`, from `cursor` on, which is left past it.
    ///
    /// A repaint asks for children in the order the last one walked them, so each step over the
    /// list is made once, and once more for each child around it that could not be taken. A child
    /// that is not there puts the cursor at the end: the rest of the content is walked.
    pub(super) fn find(&self, cursor: &mut usize, child: RenderId) -> Option<(usize, SubtreeRun)> {
        let from = std::mem::replace(cursor, self.list.len());
        let ahead = self
            .list
            .get(from..)?
            .iter()
            .position(|run| run.child == child)?;
        let at = from + ahead;
        *cursor = at + 1;
        Some((at, self.list[at]))
    }

    /// Files the run at `at` of `previous` and those inside its subtree again, for the same entries
    /// appended from `start` on.
    pub(super) fn take_again(&mut self, previous: &Self, at: usize, start: u32) {
        let run = previous.list[at];
        // u32 to usize widens on every target FLUI builds for.
        for inner in &previous.list[at - run.inside as usize..=at] {
            self.push(SubtreeRun {
                start: start + (inner.start - run.start),
                ..*inner
            });
        }
    }

    /// The room of the list.
    pub(super) fn into_room(self) -> Vec<SubtreeRun> {
        self.list
    }
}
