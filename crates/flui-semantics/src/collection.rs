//! Where a node sits in a set, a tree or a table (ADR-0206).
//!
//! A screen reader announces "item 12 of 100" from a node's position and its
//! container's size, "row 3, column 2" from a cell's place in a table, and a
//! tree item's depth from its level. Every one of these is a fact about a
//! node's *place*, not about the node, so they travel as one group
//! ([`Collection`]) and merge as one.
//!
//! **A position counts from zero, a level, a row and a column from one.** A
//! position is zero-based as AccessKit's is (the adapters add the one ARIA
//! starts at). A level, a row and a column are the numbers ARIA's authors write,
//! `1` for the first, held as [`NonZeroU32`] and [`NonZeroUsize`] so that a
//! zero-based first row cannot be passed by mistake; the translation subtracts
//! the one AccessKit does not have.
//!
//! A lazy host declares its collection ([`SemanticsCollection`]) with its
//! logical member total, and each member's index records which declaration it
//! belongs to ([`SemanticsIndexOrigin`]).

use std::num::{NonZeroU32, NonZeroUsize};
use std::rc::Rc;

use flui_foundation::RenderId;

/// How many members a set has.
///
/// A set that is virtualized publishes only some of its members, and a set
/// whose end has not been reached has no size to give. [`Self::Unknown`] says
/// so; it is never the number of members that happen to be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SetSize {
    /// The set has this many members, built or not. A count past `i32::MAX`
    /// is one the adapters cannot convert, and is read as [`Self::Unknown`]
    /// wherever it is stored, so that every reader agrees on what is published.
    Known(usize),
    /// The number of members is not known.
    Unknown,
}

impl SetSize {
    /// This size, with a count the adapters cannot represent read as unknown.
    #[must_use]
    pub(crate) const fn normalized(self) -> Self {
        match self {
            Self::Known(count) if count > i32::MAX as usize => Self::Unknown,
            other => other,
        }
    }

    /// The number of members, if it is known.
    #[must_use]
    pub const fn known(self) -> Option<usize> {
        match self {
            Self::Known(count) => Some(count),
            Self::Unknown => None,
        }
    }
}

/// The extent of a table, a grid or a tree grid.
///
/// Rows and columns are counted as the table has them, not as it has built
/// them: a virtualized table of ten thousand rows reports
/// `SetSize::Known(10_000)` however few are on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableShape {
    rows: SetSize,
    columns: SetSize,
}

impl TableShape {
    /// A table with `rows` rows and `columns` columns.
    #[must_use]
    pub const fn new(rows: SetSize, columns: SetSize) -> Self {
        Self {
            rows: rows.normalized(),
            columns: columns.normalized(),
        }
    }

    /// The number of rows.
    #[must_use]
    pub const fn rows(self) -> SetSize {
        self.rows
    }

    /// The number of columns.
    #[must_use]
    pub const fn columns(self) -> SetSize {
        self.columns
    }
}

/// Where a cell, a row or a header sits in its table, and how much of it the
/// cell covers.
///
/// A row and a column are the cell's *true* place in the table, counted from
/// one as `aria-rowindex` and `aria-colindex` are, and not its place among
/// the cells that happen to be built: a virtualized table that has built rows
/// 4000 to 4010 gives them rows 4000 to 4010.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellPosition {
    row: NonZeroUsize,
    column: NonZeroUsize,
    row_span: NonZeroUsize,
    column_span: NonZeroUsize,
}

impl CellPosition {
    /// A cell of one row and one column at `row`, `column` (both one-based).
    #[must_use]
    pub const fn new(row: NonZeroUsize, column: NonZeroUsize) -> Self {
        Self {
            row,
            column,
            row_span: NonZeroUsize::MIN,
            column_span: NonZeroUsize::MIN,
        }
    }

    /// This cell covering `rows` rows and `columns` columns.
    #[must_use]
    pub const fn spanning(self, rows: NonZeroUsize, columns: NonZeroUsize) -> Self {
        Self {
            row_span: rows,
            column_span: columns,
            ..self
        }
    }

    /// The one-based row of the cell's first row.
    #[must_use]
    pub const fn row(self) -> NonZeroUsize {
        self.row
    }

    /// The one-based column of the cell's first column.
    #[must_use]
    pub const fn column(self) -> NonZeroUsize {
        self.column
    }

    /// How many rows the cell covers.
    #[must_use]
    pub const fn row_span(self) -> NonZeroUsize {
        self.row_span
    }

    /// How many columns the cell covers.
    #[must_use]
    pub const fn column_span(self) -> NonZeroUsize {
        self.column_span
    }
}

/// The order a column or a row is sorted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SortDirection {
    /// From smallest to largest.
    Ascending,
    /// From largest to smallest.
    Descending,
    /// Sorted by a rule that is neither.
    Other,
}

/// Compact inline list-membership fields (`8 B` total): virtualized list items
/// declare `position_in_set` without allocating heap storage, while rarer
/// table/tree placement attributes share a CoW [`TablePlace`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ListPlace {
    /// `0` = `None`; `n` (`1..=(i32::MAX as u32 + 1)`) = `Some((n - 1) as usize)`.
    position_plus_one: u32,
    /// `0` = `None`; `u32::MAX` = `Some(SetSize::Unknown)`;
    /// `n` (`1..=(i32::MAX as u32 + 1)`) = `Some(SetSize::Known((n - 1) as usize))`.
    set_size_raw: u32,
}

impl ListPlace {
    const UNKNOWN_RAW: u32 = u32::MAX;
    const MAX_STORED: usize = i32::MAX as usize;

    #[inline]
    const fn position_in_set(self) -> Option<usize> {
        if self.position_plus_one == 0 {
            None
        } else {
            Some((self.position_plus_one - 1) as usize)
        }
    }

    #[inline]
    fn set_position_in_set(&mut self, value: Option<usize>) {
        self.position_plus_one = match value {
            None => 0,
            Some(index) => {
                let clamped = index.min(Self::MAX_STORED);
                u32::try_from(clamped)
                    .expect("BUG: clamped to i32::MAX")
                    .checked_add(1)
                    .expect("BUG: i32::MAX + 1 fits u32")
            }
        };
    }

    #[inline]
    const fn set_size(self) -> Option<SetSize> {
        match self.set_size_raw {
            0 => None,
            Self::UNKNOWN_RAW => Some(SetSize::Unknown),
            n => Some(SetSize::Known((n - 1) as usize)),
        }
    }

    #[inline]
    fn set_set_size(&mut self, value: Option<SetSize>) {
        self.set_size_raw = match value.map(SetSize::normalized) {
            None => 0,
            Some(SetSize::Unknown) => Self::UNKNOWN_RAW,
            Some(SetSize::Known(count)) => u32::try_from(count)
                .expect("BUG: normalized SetSize::Known fits i32::MAX")
                .checked_add(1)
                .expect("BUG: i32::MAX + 1 fits u32"),
        };
    }
}

/// Rarer table, grid and hierarchical-tree attributes, shared copy-on-write
/// so ordinary widgets and list items carry only a null pointer (`8 B`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TablePlace {
    /// The depth of a tree item, a list item or a row; `1` is the top.
    level: Option<NonZeroU32>,
    /// The extent of the table this node is.
    table: Option<TableShape>,
    /// This cell's or header's place in its table.
    cell: Option<CellPosition>,
    /// This row's own place in its table, one-based: a row has an index and
    /// no column or span.
    row: Option<NonZeroUsize>,
    /// How this header's column or row is sorted.
    sort: Option<SortDirection>,
    /// Whether the container allows more than one selected member.
    multiselectable: Option<bool>,
}

impl TablePlace {
    const EMPTY: Self = Self {
        level: None,
        table: None,
        cell: None,
        row: None,
        sort: None,
        multiselectable: None,
    };

    const fn is_empty(&self) -> bool {
        self.level.is_none()
            && self.table.is_none()
            && self.cell.is_none()
            && self.row.is_none()
            && self.sort.is_none()
            && self.multiselectable.is_none()
    }
}

/// A node's place among its siblings and in a table (ADR-0206).
///
/// Position and size are two halves of one announcement, but they live on two
/// nodes: AccessKit reads a set's size from the *container*
/// (`size_of_set_from_container`), and the position from the item. A node can
/// be both, a tree item that holds a nested list, so a node carries either or
/// both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Collection {
    list: ListPlace,
    table: Option<Rc<TablePlace>>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Collection>() == 16);

impl Collection {
    #[inline]
    pub(crate) const fn position_in_set(&self) -> Option<usize> {
        self.list.position_in_set()
    }

    #[inline]
    pub(crate) fn set_position_in_set(&mut self, value: Option<usize>) {
        self.list.set_position_in_set(value);
    }

    #[inline]
    pub(crate) const fn set_size(&self) -> Option<SetSize> {
        self.list.set_size()
    }

    #[inline]
    pub(crate) fn set_set_size(&mut self, value: Option<SetSize>) {
        self.list.set_set_size(value);
    }

    #[inline]
    fn table_ref(&self) -> &TablePlace {
        self.table.as_deref().unwrap_or(&TablePlace::EMPTY)
    }

    fn update_table(&mut self, edit: impl FnOnce(&mut TablePlace)) {
        if self.table.is_none() {
            let mut fresh = TablePlace::EMPTY;
            edit(&mut fresh);
            if !fresh.is_empty() {
                self.table = Some(Rc::new(fresh));
            }
            return;
        }
        let slot = Rc::make_mut(self.table.as_mut().expect("checked Some above"));
        edit(slot);
        if slot.is_empty() {
            self.table = None;
        }
    }

    #[inline]
    pub(crate) fn level(&self) -> Option<NonZeroU32> {
        self.table_ref().level
    }

    pub(crate) fn set_level(&mut self, level: Option<NonZeroU32>) {
        self.update_table(|t| t.level = level);
    }

    #[inline]
    pub(crate) fn table(&self) -> Option<TableShape> {
        self.table_ref().table
    }

    pub(crate) fn set_table(&mut self, shape: Option<TableShape>) {
        self.update_table(|t| t.table = shape);
    }

    #[inline]
    pub(crate) fn cell(&self) -> Option<CellPosition> {
        self.table_ref().cell
    }

    pub(crate) fn set_cell(&mut self, cell: Option<CellPosition>) {
        self.update_table(|t| t.cell = cell);
    }

    #[inline]
    pub(crate) fn row(&self) -> Option<NonZeroUsize> {
        self.table_ref().row
    }

    pub(crate) fn set_row(&mut self, row: Option<NonZeroUsize>) {
        self.update_table(|t| t.row = row);
    }

    #[inline]
    pub(crate) fn sort(&self) -> Option<SortDirection> {
        self.table_ref().sort
    }

    pub(crate) fn set_sort(&mut self, sort: Option<SortDirection>) {
        self.update_table(|t| t.sort = sort);
    }

    #[inline]
    pub(crate) fn multiselectable(&self) -> Option<bool> {
        self.table_ref().multiselectable
    }

    pub(crate) fn set_multiselectable(&mut self, multiselectable: Option<bool>) {
        self.update_table(|t| t.multiselectable = multiselectable);
    }

    /// Whether two groups describe two places that cannot be one node's:
    /// both declare the same one. Agreeing is not enough, a size included: two
    /// lists of three rows each are two sets, whose positions each restart at
    /// zero, and one container could not say so. Slivers composed into one
    /// set by a caller keep their own containers, each with the whole set's
    /// size and the positions it continues from.
    pub(crate) fn conflicts(&self, other: &Self) -> bool {
        let both = |a: bool, b: bool| a && b;
        if both(
            self.position_in_set().is_some(),
            other.position_in_set().is_some(),
        ) || both(self.set_size().is_some(), other.set_size().is_some())
        {
            return true;
        }
        let (Some(mine), Some(theirs)) = (self.table.as_deref(), other.table.as_deref()) else {
            return false;
        };
        both(mine.level.is_some(), theirs.level.is_some())
            || both(mine.table.is_some(), theirs.table.is_some())
            || both(mine.cell.is_some(), theirs.cell.is_some())
            || both(mine.row.is_some(), theirs.row.is_some())
            || both(mine.sort.is_some(), theirs.sort.is_some())
            || both(
                mine.multiselectable.is_some(),
                theirs.multiselectable.is_some(),
            )
    }

    /// Fills what this group leaves undeclared from `other`; a declared field
    /// is never replaced.
    pub(crate) fn absorb(&mut self, other: &Self) {
        if self.position_in_set().is_none() {
            self.set_position_in_set(other.position_in_set());
        }
        if self.set_size().is_none() {
            self.set_set_size(other.set_size());
        }
        if let Some(theirs) = other.table.as_ref() {
            if self.table.is_none() {
                self.table = Some(Rc::clone(theirs));
            } else {
                self.update_table(|mine| {
                    mine.level = mine.level.or(theirs.level);
                    mine.table = mine.table.or(theirs.table);
                    mine.cell = mine.cell.or(theirs.cell);
                    mine.row = mine.row.or(theirs.row);
                    mine.sort = mine.sort.or(theirs.sort);
                    mine.multiselectable = mine.multiselectable.or(theirs.multiselectable);
                });
            }
        }
    }
}

/// The accessible structure of a lazily materialized collection.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticsCollectionKind {
    /// A one-dimensional ordered set.
    List,
    /// A collection laid out in rows and columns.
    Grid,
    /// A hierarchical tree of rows.
    Tree,
}

/// Collection metadata independent of the number of materialized children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticsCollection {
    kind: SemanticsCollectionKind,
    count: Option<usize>,
}

impl SemanticsCollection {
    /// Declares a collection. `None` is an unknown total; totals outside the
    /// framework's signed set-index range also remain unknown.
    pub fn new(kind: SemanticsCollectionKind, count: Option<usize>) -> Self {
        Self {
            kind,
            count: count.filter(|count| i32::try_from(*count).is_ok()),
        }
    }

    /// The collection's accessible structure.
    #[must_use]
    pub fn kind(self) -> SemanticsCollectionKind {
        self.kind
    }

    /// The declared member count, including members outside the resident band.
    #[must_use]
    pub fn count(self) -> Option<usize> {
        self.count
    }
}

/// Which declaration an item's index belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "set membership is decided per origin, and a `_` arm would put a new one in the wrong set"
)]
pub enum SemanticsIndexOrigin {
    /// Explicit numbering supplied by an annotation.
    Authored,
    /// Automatic membership in the named render host's declared collection.
    Collection(RenderId),
}

/// Who declared a collection's membership policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticsCollectionOrigin {
    /// Explicit indexes belong to the nearest authored collection.
    Authored,
    /// The lazy host stamps membership using its own typed render identity.
    Lazy,
}
