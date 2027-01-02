//! [`Table`], [`TableRow`], and [`TableCell`] — grid layout over `RenderTable`.

use std::rc::Rc;

use flui_foundation::{TextDirection, ViewKey};
use flui_objects::RenderTable;

use crate::{Directionality, SizedBox};
use flui_foundation::CreationSite;
use flui_objects::TrackSize;
use flui_painting::styling::{BoxDecoration, DecorationGeometry, TableBorder};
use flui_painting::typography::TextBaseline;
use flui_rendering::parent_data::TableCellParentData;
use flui_rendering::parent_data::TableCellVerticalAlignment;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::StatelessView;
use flui_view::{
    BoxedView, BuildContext, ConfiguredView, IntoView, ParentDataView, View, ViewExt,
    impl_parent_data_view, impl_render_view,
};

/// One row of a [`Table`]: an optional background decoration plus its cells.
///
/// Every row must contribute exactly as many cells as the table has columns
/// — [`Table`] derives its column count from the first row and
/// debug-asserts every other row matches it.
#[derive(Clone)]
pub struct TableRow {
    decoration: Option<DecorationGeometry>,
    cells: Vec<BoxedView>,
    key: Option<Rc<dyn ViewKey>>,
}

impl std::fmt::Debug for TableRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableRow")
            .field("cells", &self.cells.len())
            .field("keyed", &self.key.is_some())
            .finish_non_exhaustive()
    }
}

impl TableRow {
    /// A row of `cells` with no background decoration.
    pub fn new(cells: Vec<BoxedView>) -> Self {
        Self {
            decoration: None,
            cells,
            key: None,
        }
    }

    /// Builder: give this row an identity that survives reordering.
    ///
    /// A keyed row keeps its cells' elements — and so their state — when the
    /// rows around it move, are inserted, or are removed. Unkeyed rows are
    /// matched to each other in order, among the unkeyed rows only, which is
    /// what lets a keyed row move past them without disturbing them.
    ///
    /// # Panics
    ///
    /// Panics if `key` is a `GlobalKey`: a row is not an element, so there is
    /// nothing for a global key to address. Key the cell instead.
    #[must_use]
    pub fn key(mut self, key: impl ViewKey + 'static) -> Self {
        assert!(
            !key.is_global_key(),
            "TableRow::key takes a local key: a row is not an element, so a \
             GlobalKey has nothing to address here — key the cell instead",
        );
        self.key = Some(Rc::new(key));
        self
    }

    /// Builder: paint `decoration` behind this row's cells.
    #[must_use]
    pub fn decoration(mut self, decoration: impl Into<DecorationGeometry>) -> Self {
        self.decoration = Some(decoration.into());
        self
    }

    /// What the row carries besides its cells.
    pub(crate) fn into_key_and_decoration(
        self,
    ) -> (Option<Rc<dyn ViewKey>>, Option<DecorationGeometry>) {
        (self.key, self.decoration)
    }
}

/// One cell, carrying the identity of the row it belongs to.
///
/// `RenderTable`'s children are one flat row-major list, so the element tree
/// reconciles them as one flat list too. Giving each cell a key derived from
/// `(row identity, column index)` makes that flat reconcile behave as a
/// row-scoped one would: a cell is matched to the
/// cell that held the same position in the same row, wherever that row has
/// moved to, and a row with no counterpart is disposed whole.
///
/// The wrapper owns no render object, so the cell's own render node still
/// attaches directly to `RenderTable`, and a `TableCell` inside it is still
/// the nearest parent-data ancestor of that node.
#[derive(Clone, StatelessView)]
struct KeyedCell {
    #[view(key)]
    key: CellKey,
    child: BoxedView,
}

/// Which of a table's rows a cell belongs to, and which cell of that row it
/// is — as identity, not as coordinates.
///
/// A part is the corresponding key when there is one and a position
/// otherwise, and the two are never confused: a keyed row is matched to the
/// row with an equal key wherever it has moved to, an unkeyed row to the
/// unkeyed row with the same ordinal *among the unkeyed rows* (which is what
/// lets a keyed row move past them without disturbing them), a keyed cell to
/// the cell with an equal key anywhere in its row, and a keyless cell to the
/// cell in the same column.
#[derive(Clone)]
enum KeyPart {
    /// The key its owner carries. Compared with `key_eq`, never by hash: the
    /// reconciler treats hashes as buckets and disambiguates semantically,
    /// and so must this.
    Keyed(Rc<dyn ViewKey>),
    /// The owner's position among its keyless peers.
    Position(usize),
}

impl KeyPart {
    fn part_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Keyed(a), Self::Keyed(b)) => a.key_eq(&**b),
            (Self::Position(a), Self::Position(b)) => a == b,
            _ => false,
        }
    }

    fn part_hash(&self) -> u64 {
        match self {
            // The discriminant keeps a key's hash out of the position space.
            Self::Keyed(key) => key.key_hash() ^ 0x9e37_79b9_7f4a_7c15,
            Self::Position(index) => *index as u64,
        }
    }
}

/// A cell's identity: its row's, then its own.
#[derive(Clone)]
struct CellKey {
    row: KeyPart,
    cell: KeyPart,
}

impl ViewKey for CellKey {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        // `key_eq` takes `&dyn ViewKey` and is
        // contractually a comparison against this key's own type — every key
        // in the workspace implements it this way (see `SaltedKey`).
        let same_kind = (other as &dyn std::any::Any).downcast_ref::<Self>(); // see above
        same_kind
            .is_some_and(|other| self.row.part_eq(&other.row) && self.cell.part_eq(&other.cell))
    }

    fn key_hash(&self) -> u64 {
        // Rotating the row's hash keeps `(row a, cell b)` apart from
        // `(row b, cell a)`.
        self.row.part_hash().rotate_left(32) ^ self.cell.part_hash()
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        Box::new(self.clone())
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CellKey(row: {:?}, cell: {:?})", self.row, self.cell)
    }

    // `is_global_key` keeps the trait default `false`: this wrapper must
    // never register a cell's own GlobalKey, which stays on the cell.
}

impl std::fmt::Debug for KeyPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keyed(key) => write!(f, "{:?}", &**key),
            Self::Position(index) => write!(f, "#{index}"),
        }
    }
}

impl KeyedCell {
    fn new(key: CellKey, child: BoxedView) -> Self {
        Self { key, child }
    }
}

impl std::fmt::Debug for KeyedCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyedCell")
            .field("key", &self.key.row)
            .field("cell", &self.key.cell)
            .finish_non_exhaustive()
    }
}

impl StatelessView for KeyedCell {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// A grid of rows that are all built and that size the columns together. For a table longer than the
/// window take [`SliverTable`](crate::SliverTable), which builds the rows near it.
///
/// Lays out `rows` in a grid: `RenderTable` resolves each column's width
/// (fixed/flex/fraction/intrinsic) and sizes each row to its tallest cell.
///
/// Backed by `RenderTable`. Defaults: `default_column_width = Flex(1.0)`,
/// `default_vertical_alignment = Top`, no border, no explicit text baseline.
///
/// Rows carry identity. `RenderTable`'s children are one flat row-major list,
/// so the element tree reconciles them as one flat list — but each cell is
/// keyed by its row's identity and its column, which makes that reconcile
/// behave as a row-scoped one would: a keyed row
/// keeps its cells wherever it moves to, unkeyed rows are matched to each
/// other in order, and a row with no counterpart is disposed whole. Wrap a
/// cell in [`TableCell`] to override its vertical alignment.
///
/// Column 0 sits against the start edge of the ambient [`Directionality`]:
/// the left edge in LTR, the right edge in RTL.
#[derive(Clone, Debug)]
pub struct Table {
    column_count: usize,
    row_decorations: Rc<[Option<DecorationGeometry>]>,
    /// `rows`' cells in row-major order, each a `KeyedCell` carrying its row's
    /// identity, held shared so cloning a `Table` is an `O(1)` refcount bump
    /// and cell storage is not duplicated across `rows` and `cells`.
    cells: Rc<[BoxedView]>,
    column_widths: Vec<(usize, TrackSize)>,
    default_column_width: TrackSize,
    default_vertical_alignment: TableCellVerticalAlignment,
    text_baseline: Option<TextBaseline>,
    border: Option<TableBorder>,
    site: CreationSite,
}

impl Table {
    /// A table of `rows`, with the default column width, alignment, no
    /// border, and no explicit text baseline.
    #[track_caller]
    pub fn new(rows: Vec<TableRow>) -> Self {
        let rows = square_up(rows);
        let column_count = rows.first().map_or(0, |row| row.cells.len());
        let (cells, row_decorations) = into_identified_cells_and_decorations(rows);
        Self {
            column_count,
            row_decorations,
            cells,
            column_widths: Vec::new(),
            default_column_width: TrackSize::Flex(1.0),
            default_vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            border: None,
            site: CreationSite::here(),
        }
    }

    /// Builder: set per-column width overrides from `(column, width)` pairs; a
    /// column named twice keeps its last width.
    #[must_use]
    pub fn column_widths(mut self, widths: impl IntoIterator<Item = (usize, TrackSize)>) -> Self {
        self.column_widths = widths.into_iter().collect();
        self
    }

    /// Builder: set the width used by columns with no explicit override.
    #[must_use]
    pub fn default_column_width(mut self, width: TrackSize) -> Self {
        self.default_column_width = width;
        self
    }

    /// Builder: set the vertical alignment used by cells with no explicit
    /// [`TableCell`] override.
    #[must_use]
    pub fn default_vertical_alignment(mut self, alignment: TableCellVerticalAlignment) -> Self {
        self.default_vertical_alignment = alignment;
        self
    }

    /// Builder: set the text baseline used by `TableCellVerticalAlignment::Baseline` cells.
    /// Without one they stand at the top.
    #[must_use]
    pub fn text_baseline(mut self, baseline: TextBaseline) -> Self {
        self.text_baseline = Some(baseline);
        self
    }

    /// Builder: set the table border.
    #[must_use]
    pub fn border(mut self, border: TableBorder) -> Self {
        self.border = Some(border);
        self
    }

    /// How wide each column is: there are as many as the first row has cells.
    fn columns(&self) -> Vec<TrackSize> {
        let mut columns = vec![self.default_column_width.clone(); self.column_count];
        for (column, width) in &self.column_widths {
            if let Some(column) = columns.get_mut(*column) {
                column.clone_from(width);
            }
        }
        columns
    }

    /// The decoration of each row, in row order, in text that runs in `direction`.
    fn row_decorations(&self, direction: TextDirection) -> Vec<Option<BoxDecoration>> {
        self.row_decorations
            .iter()
            .map(|dec| Some(dec.as_ref()?.resolve_with(|| direction)))
            .collect()
    }
}

/// `rows`' cells in row-major order, each keyed by its row's identity.
///
/// A keyed row is identified by its key's hash; an unkeyed row by its ordinal
/// among the unkeyed rows, so inserting or removing a keyed row does not
/// renumber the unkeyed ones.
/// Makes `rows` rectangular against the first row's cell count, padding a
/// short row with empty cells and dropping a long row's extras.
///
/// A table whose rows disagree used to be a `debug_assert!` here and another
/// one in the render object, which means a release build carried the ragged
/// grid all the way down: the render object floor-divides to get its row
/// count, so a trailing partial row was laid out by nothing and hit-tested by
/// nothing while still being handed to paint. Squaring up at construction
/// removes that state instead of asserting about it.
///
/// Repairing rather than rejecting is this library's rule for caller
/// configuration — the same rule `RenderViewport::set_anchor` follows for an
/// out-of-range anchor and `RenderTable` follows for a baseline alignment with
/// no text baseline. The warning is what keeps the repair from being silent.
fn square_up(rows: Vec<TableRow>) -> Vec<TableRow> {
    match rows.first().map(|row| row.cells.len()) {
        Some(columns) => square_up_to(columns, rows),
        None => rows,
    }
}

/// [`square_up`] against a cell count the caller states.
pub(crate) fn square_up_to(columns: usize, mut rows: Vec<TableRow>) -> Vec<TableRow> {
    let ragged = rows.iter().any(|row| row.cells.len() != columns);
    if !ragged {
        return rows;
    }

    let found: Vec<usize> = rows.iter().map(|row| row.cells.len()).collect();
    tracing::warn!(
        expected = columns,
        ?found,
        "a table's rows do not all have as many cells as it has columns; short \
         rows are padded with empty cells and extra cells are dropped. Give \
         every row the same number of cells."
    );

    for row in &mut rows {
        row.cells.truncate(columns);
        while row.cells.len() < columns {
            row.cells.push(SizedBox::shrink().boxed());
        }
    }
    rows
}

/// Consumes `rows` into flat `KeyedCell`-wrapped cells and per-row decorations
/// without retaining duplicate `Vec<BoxedView>` row vectors or cloning cells.
fn into_identified_cells_and_decorations(
    rows: Vec<TableRow>,
) -> (Rc<[BoxedView]>, Rc<[Option<DecorationGeometry>]>) {
    let total_cells = rows.len() * rows.first().map_or(0, |row| row.cells.len());
    let mut unkeyed_ordinal = 0usize;
    let mut cells = Vec::with_capacity(total_cells);
    let mut decorations = Vec::with_capacity(rows.len());
    for row in rows {
        let row_part = if let Some(key) = row.key {
            KeyPart::Keyed(key)
        } else {
            let ordinal = unkeyed_ordinal;
            unkeyed_ordinal += 1;
            KeyPart::Position(ordinal)
        };
        decorations.push(row.decoration);
        for (column, cell) in row.cells.into_iter().enumerate() {
            let cell_part = cell.key().map_or(KeyPart::Position(column), |key| {
                KeyPart::Keyed(Rc::from(key.clone_key()))
            });
            cells.push(
                KeyedCell::new(
                    CellKey {
                        row: row_part.clone(),
                        cell: cell_part,
                    },
                    cell,
                )
                .boxed(),
            );
        }
    }
    (cells.into(), decorations.into())
}

/// The cells of `rows`, each under the identity it has in its table. `shown` answers the view of the
/// cell in a column.
pub(crate) fn identified_cells(
    rows: &[TableRow],
    shown: impl Fn(usize, &BoxedView) -> BoxedView,
) -> Vec<BoxedView> {
    let mut unkeyed_ordinal = 0usize;
    let mut cells = Vec::with_capacity(rows.len() * rows.first().map_or(0, |r| r.cells.len()));
    for row in rows {
        let row_part = if let Some(key) = &row.key {
            KeyPart::Keyed(Rc::clone(key))
        } else {
            let ordinal = unkeyed_ordinal;
            unkeyed_ordinal += 1;
            KeyPart::Position(ordinal)
        };
        for (column, cell) in row.cells.iter().enumerate() {
            // A cell that carries its own key keeps it as its identity, so it
            // is matched to the cell with an equal key anywhere in its row —
            // the identity it had before this wrapper existed. A keyless cell
            // is matched by column, as its position in the row.
            let cell_part = cell.key().map_or(KeyPart::Position(column), |key| {
                KeyPart::Keyed(Rc::from(key.clone_key()))
            });
            cells.push(
                KeyedCell::new(
                    CellKey {
                        row: row_part.clone(),
                        cell: cell_part,
                    },
                    shown(column, cell),
                )
                .boxed(),
            );
        }
    }
    cells
}

impl ConfiguredView for Table {
    type Protocol = BoxProtocol;
    type Render = RenderTable;

    fn configure(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        _shown: Option<&RenderTable>,
    ) -> RenderTable {
        let direction = Directionality::of_render_object(ctx);
        RenderTable::new(self.columns())
            .with_vertical_alignment(self.default_vertical_alignment)
            .with_text_baseline(self.text_baseline)
            .with_border(self.border)
            .with_row_decorations(self.row_decorations(direction))
            .with_text_direction(direction)
    }

    fn has_children(&self) -> bool {
        !self.cells.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for cell in &*self.cells {
            visitor(cell);
        }
    }
}

impl_render_view!(Table, site = site);

/// Overrides a cell's vertical alignment within its [`Table`] row.
#[derive(Clone, Debug)]
pub struct TableCell {
    vertical_alignment: TableCellVerticalAlignment,
    child: BoxedView,
    site: CreationSite,
}

impl TableCell {
    /// Wraps `child`, overriding its vertical alignment to `vertical_alignment`.
    #[track_caller]
    pub fn new(vertical_alignment: TableCellVerticalAlignment, child: impl IntoView) -> Self {
        Self {
            vertical_alignment,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl TableCell {
    /// The same cell around what `wrap` makes of its child.
    pub(crate) fn map_child(mut self, wrap: impl FnOnce(BoxedView) -> BoxedView) -> Self {
        self.child = wrap(self.child);
        self
    }
}

impl ParentDataView for TableCell {
    type ParentData = TableCellParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> Self::ParentData {
        TableCellParentData::new().with_alignment(self.vertical_alignment)
    }

    fn apply_parent_data(
        &self,
        parent_data: &mut Self::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        let alignment = Some(self.vertical_alignment);
        if parent_data.vertical_alignment == alignment {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        parent_data.vertical_alignment = alignment;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn debug_type_name(&self) -> &'static str {
        "TableCell"
    }

    fn typical_ancestor_description(&self) -> &'static str {
        "Table"
    }
}

impl_parent_data_view!(TableCell, site = site);

#[cfg(test)]
mod tests {
    use flui_foundation::ValueKey;
    use flui_testing::heap::HeapCounts;
    use flui_view::prelude::StatelessView;
    use flui_view::{BuildContext, IntoView, ViewExt};

    use super::{Table, TableRow};
    use crate::SizedBox;

    #[derive(Clone, StatelessView)]
    struct KeyedTestCell {
        #[view(key)]
        key: ValueKey<(u32, u32)>,
    }

    impl StatelessView for KeyedTestCell {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(10.0, 10.0)
        }
    }

    #[test]
    fn cloning_a_keyed_table_shares_cells_and_decorations_without_heap_allocations() {
        let rows: Vec<TableRow> = (0..32_u32)
            .map(|r| {
                let cells = (0..6_u32)
                    .map(|c| {
                        KeyedTestCell {
                            key: ValueKey::new((r, c)),
                        }
                        .boxed()
                    })
                    .collect();
                TableRow::new(cells).key(ValueKey::new(r))
            })
            .collect();
        let table = Table::new(rows);
        let (counts, cloned) = HeapCounts::during(|| table.clone());
        assert_eq!(
            counts.allocations, 0,
            "cloning a Table with shared cells and decorations must not allocate: {counts:?}"
        );
        assert_eq!(cloned.cells.len(), 32 * 6);
    }
}
