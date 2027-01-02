//! A tree's visible rows in depth-first order, edited in place by the [`TreeSliver`] that owns
//! the tree's expansion, and handed to its render object as immutable revisions.
//!
//! The rows are shared copy on write: a revision holds the rows as they were when it was taken,
//! and the next edit copies them once if a revision still holds them. The roster hands out one
//! revision between two edits, so the builds between them share it and the index of its nodes.
//! Each edit is numbered by the roster's own [`IdMint`] and kept in a log of the latest
//! [`EDIT_LOG_LIMIT`], so a revision names the edits since any revision the log still reaches.
//!
//! [`TreeSliver`]: super::TreeSliver

use std::any::Any;
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{BuildHasher, Hash, RandomState};
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::IdMint;
use flui_objects::{ItemExtentDimensions, RosterEdit, RosterId, RosterRevision, TreeRowDelegate};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::retired::RetiredModelValues;

/// How many of a roster's latest edits its log keeps. A render object that applied a revision
/// older than the log reaches forgets every extent it was told, and finds the
/// row at the top of the viewport by its node ([`TreeRowDelegate::row_of`]).
pub(super) const EDIT_LOG_LIMIT: usize = 64;

/// The extent of each row of a [`TreeSliver`](super::TreeSliver), in logical pixels: one for
/// every row, or a function of the row's node and the list's dimensions.
///
/// A rule is compared by value for a fixed extent and by the identity of its function
/// otherwise; a [`TreeSliver`](super::TreeSliver) given another rule starts a new roster, and
/// every row is asked again, with the row at the top of the viewport kept there. Keep one rule
/// across rebuilds by cloning it.
pub struct TreeRowExtent<N> {
    rule: ExtentRule<N>,
}

/// A row's extent as a function of its node and the list's dimensions.
type ExtentAnswer<N> = Rc<dyn Fn(&N, &ItemExtentDimensions) -> f64>;

enum ExtentRule<N> {
    Fixed(f64),
    By(ExtentAnswer<N>),
}

impl<N> Clone for TreeRowExtent<N> {
    fn clone(&self) -> Self {
        Self {
            rule: match &self.rule {
                ExtentRule::Fixed(extent) => ExtentRule::Fixed(*extent),
                ExtentRule::By(answer) => ExtentRule::By(Rc::clone(answer)),
            },
        }
    }
}

impl<N> fmt::Debug for TreeRowExtent<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rule {
            ExtentRule::Fixed(extent) => {
                f.debug_tuple("TreeRowExtent::Fixed").field(extent).finish()
            }
            ExtentRule::By(_) => f.write_str("TreeRowExtent::By(..)"),
        }
    }
}

impl<N> TreeRowExtent<N> {
    /// Every row `extent` long. An extent that is not finite or is negative fails the layout.
    #[must_use]
    pub fn fixed(extent: f64) -> Self {
        Self {
            rule: ExtentRule::Fixed(extent),
        }
    }

    /// Each row as long as `answer` gives for its node and the list's dimensions, asked once per
    /// row between two invalidations.
    #[must_use]
    pub fn by(answer: impl Fn(&N, &ItemExtentDimensions) -> f64 + 'static) -> Self {
        Self {
            rule: ExtentRule::By(Rc::new(answer)),
        }
    }

    /// Whether `other` gives every row the same extent: an equal fixed extent, or the same
    /// function.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        match (&self.rule, &other.rule) {
            (ExtentRule::Fixed(a), ExtentRule::Fixed(b)) => a.to_bits() == b.to_bits(),
            (ExtentRule::By(a), ExtentRule::By(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn extent(&self, node: &N, dimensions: &ItemExtentDimensions) -> f64 {
        match &self.rule {
            ExtentRule::Fixed(extent) => *extent,
            ExtentRule::By(answer) => answer(node, dimensions),
        }
    }

    fn reads_dimensions(&self) -> bool {
        matches!(self.rule, ExtentRule::By(_))
    }
}

/// One visible row: its node, how deep it lies, its place among its siblings, and whether its
/// node has children to show.
#[derive(Clone, Debug)]
pub(super) struct Row<N> {
    pub(super) node: N,
    pub(super) depth: usize,
    pub(super) position: usize,
    pub(super) sibling_count: usize,
    pub(super) has_children: bool,
    pub(super) is_expanded: bool,
}

/// A tree's visible rows, the extent rule they are laid out by, and the log of their edits.
pub(super) struct Roster<N> {
    id: RosterId,
    mint: IdMint<NonZeroU64>,
    edit: NonZeroU64,
    rows: Rc<Vec<Row<N>>>,
    log: Rc<VecDeque<(NonZeroU64, RosterEdit)>>,
    extent: TreeRowExtent<N>,
    /// The revision of the rows as they are, taken by the first build after an edit.
    current: OnceCell<Rc<RosterRevisionRows<N>>>,
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Roster<N> {
    /// A roster of `rows` laid out by `extent`, under an identity no other roster holds.
    pub(super) fn new(rows: Vec<Row<N>>, extent: TreeRowExtent<N>) -> Self {
        let mint = IdMint::new();
        let edit = mint
            .next()
            .expect("BUG: a fresh mint issues its first number");
        Self {
            id: fresh_id(),
            mint,
            edit,
            rows: Rc::new(rows),
            log: Rc::default(),
            extent,
            current: OnceCell::new(),
        }
    }

    /// The rows, in depth-first order.
    pub(super) fn rows(&self) -> &[Row<N>] {
        &self.rows
    }

    /// The row of `node`.
    ///
    /// Complexity: `O(n)`.
    pub(super) fn index_of(&self, node: &N) -> Option<usize> {
        self.rows.iter().position(|row| row.node == *node)
    }

    /// The rows of the visible descendants of row `at`: every row after it that lies deeper.
    pub(super) fn block(&self, at: usize) -> Range<usize> {
        let Some(row) = self.rows.get(at) else {
            return at..at;
        };
        let depth = row.depth;
        let end = self.rows[at + 1..]
            .iter()
            .position(|row| row.depth <= depth)
            .map_or(self.rows.len(), |past| at + 1 + past);
        at + 1..end
    }

    /// Makes the rows this roster's alone, so the [`splice`](Self::splice) that follows runs
    /// none of the application's code: the revision of the rows as they are is let go of, and
    /// rows a revision still holds are copied, which clones their nodes.
    ///
    /// A `Clone` that panics leaves the rows as they were, and the copies made so far kept by
    /// `retired_model_values`.
    pub(super) fn unshare(&mut self, retired_model_values: &RetiredModelValues) {
        if let Some(current) = self.current.take() {
            // The last holder of a revision drops the nodes of its index.
            retired_model_values.keep(current);
        }
        if Rc::get_mut(&mut self.rows).is_some() {
            return;
        }
        let mut copy = retired_model_values.hold(Vec::with_capacity(self.rows.len()));
        for row in self.rows.iter() {
            copy.push(row.clone());
        }
        self.rows = Rc::new(copy.take());
    }

    /// Updates `is_expanded` in place on every visible row with children whose node equals `node`,
    /// running `Eq` before unsharing so a panicking comparison or clone leaves the roster intact.
    pub(super) fn set_expanded(
        &mut self,
        node: &N,
        expanded: bool,
        retired_model_values: &RetiredModelValues,
    ) {
        let matching: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(at, row)| {
                (row.has_children && row.is_expanded != expanded && row.node == *node).then_some(at)
            })
            .collect();
        if matching.is_empty() {
            return;
        }
        self.unshare(retired_model_values);
        let rows = Rc::make_mut(&mut self.rows);
        for at in matching {
            rows[at].is_expanded = expanded;
        }
    }

    /// Replaces the rows in `removed` with `inserted`, as one edit, and returns the rows it
    /// removed.
    ///
    /// The rows and the edit number change together, with no code the tree does not own between
    /// them: the removed rows are handed back rather than dropped, since a node's `Drop` is the
    /// application's, and the caller releases them once its state is committed. The rows are
    /// [unshared](Self::unshare) first; a caller that has more to change with the rows unshares
    /// them before its first change, so the edit itself cannot fail.
    #[must_use = "the removed rows are released once the tree's state is committed"]
    pub(super) fn splice(
        &mut self,
        removed: Range<usize>,
        inserted: Vec<Row<N>>,
        retired_model_values: &RetiredModelValues,
    ) -> Vec<Row<N>> {
        let edit = RosterEdit::new(removed.start, removed.len(), inserted.len());
        if edit.removed == 0 && edit.inserted == 0 {
            return Vec::new();
        }
        let inserted = retired_model_values.hold(inserted);
        self.unshare(retired_model_values);
        let gone: Vec<Row<N>> = Rc::make_mut(&mut self.rows)
            .splice(removed, inserted.take())
            .collect();
        if let Ok(number) = self.mint.next() {
            self.edit = number;
            let log = Rc::make_mut(&mut self.log);
            log.push_back((number, edit));
            if log.len() > EDIT_LOG_LIMIT {
                log.pop_front();
            }
        } else {
            // Every edit number of this identity is spent: the rows go on under a new identity,
            // which a render object meets as a replaced roster and resets.
            self.id = fresh_id();
            self.mint = IdMint::new();
            self.edit = self
                .mint
                .next()
                .expect("BUG: a fresh mint issues its first number");
            self.log = Rc::default();
        }
        gone
    }

    /// The revision of the rows as they are, which no later edit changes: the same one until
    /// the next edit.
    pub(super) fn revision(&self) -> Rc<RosterRevisionRows<N>> {
        Rc::clone(self.current.get_or_init(|| {
            Rc::new(RosterRevisionRows {
                revision: RosterRevision::new(self.id, self.edit),
                rows: Rc::clone(&self.rows),
                log: Rc::clone(&self.log),
                extent: self.extent.clone(),
                index: OnceCell::new(),
            })
        }))
    }
}

/// An identity no other roster in the process holds.
fn fresh_id() -> RosterId {
    RosterId::try_new().expect("BUG: a process issues fewer than 2^64 tree rosters")
}

/// Hash-bucketed row lookup over [`RosterRevisionRows::rows`] so indexing a revision never
/// clones the application's nodes.
type RowIndex = (RandomState, FxHashMap<u64, SmallVec<[usize; 1]>>);

/// One revision of a [`Roster`], as the render object reads it.
pub(super) struct RosterRevisionRows<N> {
    revision: RosterRevision,
    rows: Rc<Vec<Row<N>>>,
    log: Rc<VecDeque<(NonZeroU64, RosterEdit)>>,
    extent: TreeRowExtent<N>,
    /// Each node's row by hash into `rows`, built the first time a key is looked up without
    /// cloning `N`.
    index: OnceCell<RowIndex>,
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> RosterRevisionRows<N> {
    /// The row at `index`.
    pub(super) fn row(&self, index: usize) -> Option<&Row<N>> {
        self.rows.get(index)
    }

    /// The row of `node` in this revision. A node listed twice answers its first row, and the
    /// duplicate is logged once.
    pub(super) fn index_of(&self, node: &N) -> Option<usize> {
        let (hasher, buckets) = self.index.get_or_init(|| {
            let hasher = RandomState::new();
            let mut index: FxHashMap<u64, SmallVec<[usize; 1]>> =
                FxHashMap::with_capacity_and_hasher(self.rows.len(), rustc_hash::FxBuildHasher);
            for (at, row) in self.rows.iter().enumerate() {
                let hash = hasher.hash_one(&row.node);
                let bucket = index.entry(hash).or_default();
                if let Some(&first) = bucket.iter().find(|&&first| self.rows[first].node == row.node)
                {
                    tracing::error!(node = ?row.node, first, again = at, "a tree lists one node in two rows; its key finds the first");
                } else {
                    bucket.push(at);
                }
            }
            (hasher, index)
        });
        let hash = hasher.hash_one(node);
        buckets
            .get(&hash)?
            .iter()
            .copied()
            .find(|&at| self.rows[at].node == *node)
    }
}

impl<N> fmt::Debug for RosterRevisionRows<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RosterRevisionRows")
            .field("revision", &self.revision)
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> TreeRowDelegate for RosterRevisionRows<N> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.rows
            .get(index)
            .map_or(0.0, |row| self.extent.extent(&row.node, dimensions))
    }

    fn depends_on_dimensions(&self) -> bool {
        self.extent.reads_dimensions()
    }

    fn depth(&self, index: usize) -> usize {
        self.rows.get(index).map_or(0, |row| row.depth)
    }

    fn revision(&self) -> RosterRevision {
        self.revision
    }

    fn edits_since(&self, since: RosterRevision) -> Option<Vec<RosterEdit>> {
        if since.roster() != self.revision.roster() || since.edit() > self.revision.edit() {
            return None;
        }
        if since == self.revision {
            return Some(Vec::new());
        }
        let next = since.edit().checked_add(1)?;
        let first = self.log.iter().position(|&(number, _)| number == next)?;
        let edits = self
            .log
            .iter()
            .skip(first)
            .map(|&(_, edit)| edit)
            .collect::<Vec<RosterEdit>>();
        Some(edits)
    }

    /// The row of this revision that holds the node of `row` of `earlier`, another revision
    /// of a tree of the same node type: the row the render object keeps in place across a
    /// roster it cannot edit into this one.
    ///
    /// Complexity: `O(n)` for the first row asked of a revision, which builds its node index.
    fn row_of(&self, earlier: &dyn TreeRowDelegate, row: usize) -> Option<usize> {
        let earlier = (earlier as &dyn Any).downcast_ref::<Self>()?;
        self.index_of(&earlier.row(row)?.node)
    }
}
