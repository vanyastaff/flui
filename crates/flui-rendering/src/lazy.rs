//! What a lazy render object asks of its host: [`LazyKey`], the position of a child it wants
//! built; a [`KeyRegion`], the set of positions it keeps; and [`LazyDemand`], the one value a
//! layout pass states with both.
//!
//! A lazy object lays out more children than exist. For each absent one it names a key, through a
//! [`DemandPass`] its layout context opens
//! ([`LayoutContext::demand_pass`](crate::context::LayoutContext::demand_pass)), and it ends the
//! pass with the region it keeps
//! ([`LayoutContext::retain`](crate::context::LayoutContext::retain)). The pipeline records the
//! node, and the host takes the demand from the object between two layout passes: it evicts the
//! children the region does not contain and builds the ones the object wants.
//!
//! ```
//! # use flui_foundation::{Leaf, geometry::Size};
//! # use flui_foundation::inspect::{Fields, Inspect};
//! use flui_rendering::context::BoxLayoutContext;
//! use flui_rendering::lazy::{IndexBand, LazyDemand};
//! # use flui_rendering::parent_data::BoxParentData;
//! # use flui_rendering::{RenderResult, traits::RenderBox};
//!
//! /// Asks for its first ten children.
//! #[derive(Debug)]
//! struct FirstTen {
//!     demand: LazyDemand<usize>,
//! }
//! # impl Inspect for FirstTen {
//! #     fn kind(&self) -> &'static str { "FirstTen" }
//! #     fn inspect(&self, _: &mut Fields<'_>) {}
//! # }
//!
//! impl RenderBox for FirstTen {
//! #   type Arity = Leaf;
//! #   type ParentData = BoxParentData;
//!     fn perform_layout(
//!         &mut self,
//!         ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
//!     ) -> RenderResult<Size> {
//!         let mut pass = ctx.demand_pass(&mut self.demand);
//!         for index in 0..10 {
//!             let _asked = pass.want(index);
//!         }
//!         ctx.retain(pass, IndexBand::new(0..10));
//!         Ok(ctx.constraints().smallest())
//!     }
//! }
//! ```

use flui_foundation::ShortSort as _;
use std::fmt;
use std::ops::Range;

use crate::protocol::ChildLayout;

mod slot;

pub use slot::{CellParentData, LazyParentData, LazySlot, lazy_slot_of};

/// The children one service of a host builds.
///
/// A window that lacks more fills over several services, the keys its viewport shows first. The
/// number is the window an object serves for a count that means "none", so one service still
/// builds that window whole.
pub const MAX_BUILT_PER_SERVICE: usize = 1_000;

/// The absent keys a demand holds in each of its buffers: the keys a pass wants, and the keys the
/// builder declined.
///
/// An application gives the extents and the count a window is computed from, so the buffer a pass
/// fills has to end somewhere: ten million rows of a ten-thousandth of a pixel all lie in one
/// window.
pub const MAX_ABSENT_KEYS: usize = 1_000_000;

/// Keeps [`LazyKey`] closed, so that every comparison and every `Debug` of a key that a host runs
/// while it is borrowed is this crate's code.
mod sealed {
    pub trait Sealed {}

    impl Sealed for usize {}
    impl Sealed for super::CellIndex {}
}

/// The position of a lazy child among its siblings: where it sits, not which item it shows.
///
/// A key is `Copy`, so sorting, swapping and clearing a buffer of keys runs no `Clone` and no
/// `Drop`. It is ordered and not hashed: the order is that of the host's children, of the calls
/// of its builder and of its render children.
///
/// The trait is sealed. Its implementations are `usize`, the index of a list or a grid, and
/// [`CellIndex`], the cell of a two-axis viewport.
pub trait LazyKey: Copy + Ord + fmt::Debug + sealed::Sealed + 'static {
    /// The set of keys a layout pass keeps built.
    type Region: KeyRegion<Self>;

    /// The key `slot` holds, or `None` when it holds a key of another type.
    fn of_slot(slot: LazySlot) -> Option<Self>;
}

/// A set of keys, answered without a walk. `Default` is the set that holds none.
///
/// Nothing iterates a region: a band over ten million rows that take no room costs what a band
/// of ten rows costs.
pub trait KeyRegion<K>: Copy + Default + PartialEq + fmt::Debug {
    /// Whether the region keeps `key`.
    fn contains(&self, key: K) -> bool;

    /// Whether the viewport shows `key`, and does not hold it only for its cache extent. A region
    /// that was told no shown part shows every key it contains.
    fn shows(&self, key: K) -> bool;

    /// Whether the region keeps a key for the child that stands at it, as a list does for its stuck
    /// header. The data may have changed since the layout that stated the region, and the child
    /// stands at another key then, so a service that brought the new data evicts nothing by it and
    /// waits for the next region. A region that holds places and not a child, a table's pinned rows
    /// among them, answers `false`.
    fn follows_a_child(&self) -> bool {
        false
    }
}

impl LazyKey for usize {
    type Region = IndexBand;

    fn of_slot(slot: LazySlot) -> Option<Self> {
        match slot {
            LazySlot::Index(slot) => Some(slot.logical),
            LazySlot::Cell(_) => None,
        }
    }
}

impl LazyKey for CellIndex {
    type Region = CellRegion;

    fn of_slot(slot: LazySlot) -> Option<Self> {
        match slot {
            LazySlot::Cell(cell) => Some(cell),
            LazySlot::Index(_) => None,
        }
    }
}

/// Whether `position` lies in the half-open run `(first, end)`, which is empty when `end` is not
/// past `first`.
const fn lies_in(run: (usize, usize), position: usize) -> bool {
    run.0 <= position && position < run.1
}

/// A half-open run of indices, the part of it the viewport shows, and one index kept in it or
/// outside it.
///
/// ```
/// use flui_rendering::lazy::{IndexBand, KeyRegion};
///
/// // Rows 8 to 19 are built, the viewport shows 10 to 17, and the header at 3 is stuck.
/// let band = IndexBand::new(8..20).showing(10..18).keeping(Some(3));
/// assert!(band.contains(8) && !band.shows(8));
/// assert!(band.contains(3) && band.shows(3));
/// assert!(!band.contains(4));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexBand {
    first: usize,
    end: usize,
    shown: (usize, usize),
    kept: Option<usize>,
}

impl IndexBand {
    /// The band of `indices`, all of them shown.
    #[must_use]
    pub const fn new(indices: Range<usize>) -> Self {
        Self {
            first: indices.start,
            end: indices.end,
            shown: (indices.start, indices.end),
            kept: None,
        }
    }

    /// The same band, of which the viewport shows `indices`.
    #[must_use]
    pub const fn showing(mut self, indices: Range<usize>) -> Self {
        self.shown = (indices.start, indices.end);
        self
    }

    /// The same band, which also keeps `index` and shows it, wherever it lies: a list's stuck header.
    #[must_use]
    pub const fn keeping(mut self, index: Option<usize>) -> Self {
        self.kept = index;
        self
    }
}

impl KeyRegion<usize> for IndexBand {
    fn contains(&self, key: usize) -> bool {
        lies_in((self.first, self.end), key) || self.kept == Some(key)
    }

    fn shows(&self, key: usize) -> bool {
        self.kept == Some(key) || (lies_in(self.shown, key) && lies_in((self.first, self.end), key))
    }

    fn follows_a_child(&self) -> bool {
        self.kept.is_some()
    }
}

/// The row and the column of a cell of a two-axis viewport, ordered by row and then by column:
/// the cells of one row are adjacent, and the order is reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a cell of a table is in one row and one column"
)]
pub struct CellIndex {
    /// The row, from 0.
    pub row: usize,
    /// The column, from 0.
    pub column: usize,
}

/// Every cell whose row is in `rows` and whose column is in `columns`.
///
/// ```
/// use flui_rendering::lazy::{AxisRuns, CellIndex, CellRegion, KeyRegion};
///
/// // The header row and column, and the body of rows 40 to 59 by columns 3 to 9.
/// let table = CellRegion::new(
///     AxisRuns::new(40..60).leading(0..1),
///     AxisRuns::new(3..10).leading(0..1),
/// );
/// assert!(table.contains(CellIndex { row: 0, column: 5 }));
/// assert!(table.contains(CellIndex { row: 0, column: 0 }));
/// assert!(!table.contains(CellIndex { row: 1, column: 5 }));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellRegion {
    rows: AxisRuns,
    columns: AxisRuns,
}

impl CellRegion {
    /// The cells of `rows` by `columns`.
    #[must_use]
    pub const fn new(rows: AxisRuns, columns: AxisRuns) -> Self {
        Self { rows, columns }
    }
}

impl KeyRegion<CellIndex> for CellRegion {
    fn contains(&self, key: CellIndex) -> bool {
        self.rows.contains(key.row) && self.columns.contains(key.column)
    }

    fn shows(&self, key: CellIndex) -> bool {
        self.rows.shows(key.row) && self.columns.shows(key.column)
    }
}

/// Up to three half-open runs along one axis: a leading pinned run, the body and a trailing
/// pinned run; and the part of the body the viewport shows. A pinned run is always shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AxisRuns {
    leading: (usize, usize),
    body: (usize, usize),
    trailing: (usize, usize),
    shown: (usize, usize),
}

impl AxisRuns {
    /// The run `body`, all of it shown, with no pinned run.
    #[must_use]
    pub const fn new(body: Range<usize>) -> Self {
        Self {
            leading: (0, 0),
            body: (body.start, body.end),
            trailing: (0, 0),
            shown: (body.start, body.end),
        }
    }

    /// The same runs, with `pinned` as the leading pinned run.
    #[must_use]
    pub const fn leading(mut self, pinned: Range<usize>) -> Self {
        self.leading = (pinned.start, pinned.end);
        self
    }

    /// The same runs, with `pinned` as the trailing pinned run.
    #[must_use]
    pub const fn trailing(mut self, pinned: Range<usize>) -> Self {
        self.trailing = (pinned.start, pinned.end);
        self
    }

    /// The same runs, of whose body the viewport shows `positions`.
    #[must_use]
    pub const fn showing(mut self, positions: Range<usize>) -> Self {
        self.shown = (positions.start, positions.end);
        self
    }

    const fn is_pinned(&self, position: usize) -> bool {
        lies_in(self.leading, position) || lies_in(self.trailing, position)
    }

    const fn contains(&self, position: usize) -> bool {
        self.is_pinned(position) || lies_in(self.body, position)
    }

    const fn shows(&self, position: usize) -> bool {
        self.is_pinned(position) || (lies_in(self.body, position) && lies_in(self.shown, position))
    }
}

/// What a lazy object asks of its host: the region it keeps and the absent keys it wants.
///
/// It is a field of the render object. A layout pass states it as a whole, so of two passes
/// before a service the later one stands. The host reads it between passes with
/// [`take`](Self::take), and tells it what became of the keys: [`restore`](Self::restore) for
/// those it did not build, [`decline`](Self::decline) for those its builder has no child for.
///
/// The three buffers keep the capacity of the largest pass for the life of the object, so a pass
/// no larger than the ones before it asks nothing of the heap.
#[derive(Debug)]
pub struct LazyDemand<K: LazyKey> {
    /// The region of the last committed pass.
    region: Option<K::Region>,
    /// The keys of the last committed pass, ascending, until a host takes them.
    wanted: Vec<K>,
    /// Whether a pass committed, or keys were given back, since the last `take`.
    untaken: bool,
    /// The keys the pass under way has named, in the order it named them.
    named: Vec<K>,
    /// The keys of the region the builder has no child for, ascending.
    declined: Vec<K>,
}

impl<K: LazyKey> Default for LazyDemand<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: LazyKey> LazyDemand<K> {
    /// A demand no pass has stated.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            region: None,
            wanted: Vec::new(),
            untaken: false,
            named: Vec::new(),
            declined: Vec::new(),
        }
    }

    /// The region of the last committed pass; `None` before the first.
    #[must_use]
    pub const fn region(&self) -> Option<K::Region> {
        self.region
    }

    /// Moves the wanted keys of a commit the host has not taken into `wanted`, ascending, and
    /// returns its region; `None`, with `wanted` left empty, when no pass committed since the
    /// last call.
    pub fn take(&mut self, wanted: &mut Vec<K>) -> Option<K::Region> {
        wanted.clear();
        if !std::mem::take(&mut self.untaken) {
            return None;
        }
        std::mem::swap(&mut self.wanted, wanted);
        self.region
    }

    /// Gives back the keys of the last [`take`](Self::take) that a service did not build,
    /// ascending, so that the next `take` answers its region again with them, even when there are
    /// none. A pass committed since that `take` stands, and `unbuilt` is cleared either way.
    pub fn restore(&mut self, unbuilt: &mut Vec<K>) {
        debug_assert!(
            unbuilt.is_sorted(),
            "BUG: a service gives its keys back ascending"
        );
        if !self.untaken && self.region.is_some() {
            std::mem::swap(&mut self.wanted, unbuilt);
            self.untaken = true;
        }
        unbuilt.clear();
    }

    /// Records `keys`, ascending, as keys the builder answered `None` for, and says whether it
    /// recorded one it did not hold. A key the committed region does not hold is left out, and so
    /// is one past [`MAX_ABSENT_KEYS`].
    ///
    /// [`DemandPass::want`] answers [`ChildLayout::NoChild`] for a recorded key until a pass
    /// commits a region without it or [`forget_declined`](Self::forget_declined) runs.
    pub fn decline(&mut self, keys: &[K]) -> bool {
        debug_assert!(
            keys.is_sorted(),
            "BUG: a service declines its keys ascending"
        );
        let Some(region) = self.region else {
            return false;
        };
        let held = self.declined.len();
        for &key in keys {
            if self.declined.len() == MAX_ABSENT_KEYS {
                break;
            }
            let recorded = self.declined[..held].binary_search(&key).is_ok()
                || self.declined[held..].last() == Some(&key);
            if !recorded && region.contains(key) {
                self.declined.push(key);
            }
        }
        let grew = self.declined.len() > held;
        if grew {
            self.declined.sort_short();
        }
        grew
    }

    /// Forgets every declined key, and says whether it held one: the builder that declined them
    /// was replaced.
    pub fn forget_declined(&mut self) -> bool {
        let held = !self.declined.is_empty();
        self.declined.clear();
        held
    }
}

/// One layout pass's statement. Dropped without
/// [`retain`](crate::context::LayoutContext::retain), it changes nothing.
#[derive(Debug)]
#[must_use = "a pass states nothing until the layout context retains it"]
pub struct DemandPass<'d, K: LazyKey> {
    demand: &'d mut LazyDemand<K>,
    /// Whether a pipeline, which a host may serve, lays the node out.
    served: bool,
    /// How many declined keys lie before the key named last.
    declined_before: usize,
}

impl<'d, K: LazyKey> DemandPass<'d, K> {
    pub(crate) fn open(demand: &'d mut LazyDemand<K>, served: bool) -> Self {
        // What a pass that did not finish named is of no later pass.
        demand.named.clear();
        Self {
            demand,
            served,
            declined_before: 0,
        }
    }

    /// Names `key`, whose child is absent. [`ChildLayout::NoChild`] when the demand holds the key
    /// as declined; [`ChildLayout::Scheduled`] otherwise, with the key recorded as wanted;
    /// [`ChildLayout::Unwired`] when no pipeline lays the node out.
    ///
    /// Past [`MAX_ABSENT_KEYS`] keys the answer is the same and nothing is recorded: the key is
    /// owed, and a later pass names it once keys before it are built or declined.
    pub fn want(&mut self, key: K) -> ChildLayout {
        if !self.served {
            return ChildLayout::Unwired;
        }
        if self.is_declined(key) {
            return ChildLayout::NoChild;
        }
        if self.demand.named.len() < MAX_ABSENT_KEYS {
            self.demand.named.push(key);
        }
        ChildLayout::Scheduled
    }

    /// Whether the builder declined `key`. A walk that asks ascending moves over the declined
    /// keys once; any other order searches them.
    fn is_declined(&mut self, key: K) -> bool {
        let declined = &self.demand.declined;
        if declined.is_empty() {
            return false;
        }
        let at = self.declined_before;
        let behind = at == 0 || declined[at - 1] < key;
        let ends_at = |at: usize| declined.get(at).is_none_or(|&next| key <= next);
        self.declined_before = if behind && ends_at(at) {
            at
        } else if behind && ends_at(at + 1) {
            at + 1
        } else {
            declined.partition_point(|&held| held < key)
        };
        declined.get(self.declined_before) == Some(&key)
    }

    /// Replaces the demand with what this pass named and `region`, both together, and says
    /// whether it did: an unserved pass states nothing.
    pub(crate) fn commit(self, region: K::Region) -> bool {
        let Self { demand, served, .. } = self;
        if !served {
            return false;
        }
        demand.named.retain(|&key| region.contains(key));
        demand.named.sort_short();
        demand.named.dedup();
        std::mem::swap(&mut demand.wanted, &mut demand.named);
        if demand.region != Some(region) {
            demand.declined.retain(|&key| region.contains(key));
            demand.region = Some(region);
        }
        demand.untaken = true;
        true
    }
}
