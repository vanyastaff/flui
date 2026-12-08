//! What a tree sliver reads of its rows: one immutable revision of a roster, the revision's
//! identity, and the edits that led to it.
//!
//! A roster is the visible nodes of a tree in depth-first order, owned by the widget that holds
//! the tree's expansion state. The render object never reads the roster itself: it holds one
//! [`TreeRowDelegate`], a revision whose answers never change for its life, and is handed the
//! next one when the roster changes. The edits between the revision its offset index applied
//! and the new one are spliced into the index in order, so a row keeps its stored extent across
//! rows inserted or removed elsewhere.

use std::any::Any;
use std::fmt;
use std::num::NonZeroU64;

use flui_foundation::{AtomicIdMint, IdExhausted};

use crate::sliver::item_extent::ItemExtentDimensions;

/// The identity of one roster: every revision of it carries it, and a replaced roster has
/// another, so the revision numbers of one never answer for the other.
///
/// Issued by one process-wide [`AtomicIdMint`] (ADR-0313) and never reissued: once every
/// nonzero `u64` has been issued the mint refuses with [`IdExhausted`] for good. Atomic because
/// every thread that hosts a UI runtime mints from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RosterId(NonZeroU64);

impl RosterId {
    /// A roster identity no other roster in the process holds.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once the process has issued every identity.
    pub fn try_new() -> Result<Self, IdExhausted> {
        static MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();
        MINT.next().map(Self)
    }
}

/// One revision of a roster: its identity and the number of the edit that made it.
///
/// Edit numbers are issued by the roster's own [`IdMint`](flui_foundation::IdMint), consecutive
/// from its first: the roster's first revision takes the number its mint issues first, 1, and each
/// edit the next, so the revision after `n` edits of a roster is `n + 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RosterRevision {
    roster: RosterId,
    edit: NonZeroU64,
}

impl RosterRevision {
    /// The revision of `roster` that edit number `edit` made.
    #[must_use]
    pub const fn new(roster: RosterId, edit: NonZeroU64) -> Self {
        Self { roster, edit }
    }

    /// The roster this is a revision of.
    #[must_use]
    pub const fn roster(self) -> RosterId {
        self.roster
    }

    /// The number of the edit that made this revision.
    #[must_use]
    pub const fn edit(self) -> NonZeroU64 {
        self.edit
    }
}

/// One edit of a roster: `removed` rows leave at row `at`, and `inserted` rows take their
/// place. An expansion inserts the rows of a node's visible descendants after it; a collapse,
/// when it ends, removes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RosterEdit {
    /// The first row the edit changes, in the revision before it.
    pub at: usize,
    /// How many rows leave, from `at` on.
    pub removed: usize,
    /// How many rows arrive at `at`.
    pub inserted: usize,
}

impl RosterEdit {
    /// The edit that replaces `removed` rows at `at` with `inserted` new ones.
    #[must_use]
    pub const fn new(at: usize, removed: usize, inserted: usize) -> Self {
        Self {
            at,
            removed,
            inserted,
        }
    }
}

/// One revision of a tree's visible rows, as `RenderTreeSliver` reads it.
///
/// An implementor is immutable: every answer it gives is the same for its whole life, so no
/// answer can come from a revision the render object's offset index has not applied. A change
/// of the rows is a new value with a new [`revision`](Self::revision).
///
/// A row's extent is asked once between two invalidations, as
/// [`ItemExtentDelegate::extent`](crate::ItemExtentDelegate::extent) is, and an answer that is
/// not finite or is negative fails the layout.
pub trait TreeRowDelegate: Any + fmt::Debug {
    /// How many rows the revision holds: the count's one source.
    fn len(&self) -> usize;

    /// Whether the revision holds no row.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The main-axis extent of row `index`, in logical pixels.
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64;

    /// Whether [`extent`](Self::extent) reads its dimensions; false keeps every answer across a
    /// resize.
    fn depends_on_dimensions(&self) -> bool {
        true
    }

    /// How deep row `index` lies: 0 for a root, one more per ancestor.
    fn depth(&self, index: usize) -> usize;

    /// This revision.
    fn revision(&self) -> RosterRevision;

    /// The edits after `since` that make this revision, oldest first: empty for this revision
    /// itself, `None` when `since` is a revision of another roster, a later one, or one the
    /// bounded log no longer reaches.
    fn edits_since(&self, since: RosterRevision) -> Option<Vec<RosterEdit>>;

    /// The row of this revision that holds what row `row` of `earlier` held, asked when this
    /// revision's edits do not lead from `earlier`: another roster, or more edits than its log
    /// keeps. The render object then asks every row again, and keeps the row at the top of the
    /// viewport in place when this answers where it went.
    ///
    /// `None`, the default, keeps nothing in place: the new rows are shown from the scroll
    /// offset the old ones were. An implementor whose rows have an identity (a tree's nodes)
    /// reads `earlier` as its own type through [`Any`] and looks the row's identity up.
    fn row_of(&self, _earlier: &dyn TreeRowDelegate, _row: usize) -> Option<usize> {
        None
    }
}
