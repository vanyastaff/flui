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
//! A content has a list where the first child asked is painted where it was. A first paint, a
//! scroll and a resize place that child anew, so they file nothing and allocate nothing.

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
    /// Every run of the content, or none where it files none.
    list: Vec<SubtreeRun>,
    /// Whether the content files its runs, once its first child was asked.
    files: Option<bool>,
}

/// The runs of the contents that file them, by boundary and `None` for the frame node.
pub(in crate::pipeline::owner) type RunsOfContents = FxHashMap<Option<RenderId>, SubtreeRuns>;

impl SubtreeRuns {
    /// Whether no child of the content was asked yet: the first one decides whether its runs are filed.
    pub(super) fn undecided(&self) -> bool {
        self.files.is_none()
    }

    /// Files no run of the content.
    pub(super) fn file_none(&mut self) {
        self.files = Some(false);
    }

    /// Files each run of the content in the empty `list`, of which `expected` are likely.
    pub(super) fn file_in(&mut self, list: Vec<SubtreeRun>, expected: usize) {
        debug_assert!(
            self.undecided(),
            "BUG: a list holds every run of its content"
        );
        debug_assert!(list.is_empty(), "BUG: the room of a list is empty");
        self.list = list;
        // A room a little short of the expected is not doubled for it.
        self.list.reserve_exact(expected);
        self.files = Some(true);
    }

    pub(super) fn push(&mut self, run: SubtreeRun) {
        if self.files == Some(true) {
            self.list.push(run);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// How many runs are filed so far.
    pub(super) fn len(&self) -> u32 {
        u32::try_from(self.list.len()).expect("BUG: a content has fewer runs than u32 counts")
    }

    /// Drops every run after the first `len`: those of a subtree the content does not keep.
    pub(super) fn truncate(&mut self, len: u32) {
        // u32 to usize widens on every target FLUI builds for.
        self.list.truncate(len as usize);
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
