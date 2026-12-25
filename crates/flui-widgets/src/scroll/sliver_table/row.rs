//! One row of a [`SliverTable`](super::SliverTable): a table of one row that lays its columns out
//! by the record all of them share.

use std::rc::Rc;

use flui_foundation::ViewKey;
use flui_objects::{ColumnContent, RenderTable, TrackSize};
use flui_painting::styling::{
    BorderRadius, BorderRadiusExt as _, BorderSide, BoxDecoration, TableBorder,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::parent_data::TableCellVerticalAlignment;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::ElementKind;
use flui_view::{BoxedView, RenderObjectContext, RenderView, View};

use crate::Directionality;
use crate::layout::{TableRow, identified_cells, square_up_to};

/// What the rows of one table have in common.
#[derive(Clone, Debug)]
pub(super) struct Columns {
    pub(super) sizes: Rc<[TrackSize]>,
    pub(super) content: Rc<ColumnContent>,
    pub(super) vertical_alignment: TableCellVerticalAlignment,
    /// The border of the whole table.
    pub(super) border: Option<TableBorder>,
}

/// One row of cells under shared [`Columns`].
#[derive(Clone, Debug)]
pub(super) struct RowOfTable {
    columns: Columns,
    key: Option<Box<dyn ViewKey>>,
    decoration: Option<BoxDecoration>,
    cells: Vec<BoxedView>,
    border: Option<TableBorder>,
}

impl RowOfTable {
    pub(super) fn new(columns: &Columns, row: TableRow, place: Place) -> Self {
        let rows = square_up_to(columns.sizes.len(), vec![row]);
        let cells = identified_cells(&rows);
        let (key, decoration) = rows
            .into_iter()
            .next()
            .map_or((None, None), TableRow::into_key_and_decoration);
        Self {
            columns: columns.clone(),
            key,
            decoration,
            cells,
            border: columns
                .border
                .as_ref()
                .map(|border| border_at(border, place)),
        }
    }

    fn configure(
        &self,
        table: &mut RenderTable,
        ctx: &RenderObjectContext<'_>,
    ) -> RenderUpdateImpact {
        let sizes = self.columns.sizes.iter().cloned().enumerate();
        table.set_column_count(self.columns.sizes.len())
            | table.set_column_widths(sizes.collect())
            | table.set_default_vertical_alignment(self.columns.vertical_alignment)
            | table.set_border(self.border)
            | table.set_row_decorations(vec![self.decoration.clone()])
            | table.set_text_direction(Directionality::of_render_object(ctx))
            | table.set_shared_content(Some(Rc::clone(&self.columns.content)))
    }
}

impl RenderView for RowOfTable {
    type Protocol = BoxProtocol;
    type RenderObject = RenderTable;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> RenderTable {
        let mut table = RenderTable::new(self.columns.sizes.len());
        // A render object that is not in a tree has no mark to make.
        let _ = self.configure(&mut table, ctx);
        table
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderTable,
    ) -> RenderUpdateImpact {
        self.configure(render_object, ctx)
    }

    fn has_children(&self) -> bool {
        !self.cells.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for cell in &self.cells {
            visitor(cell);
        }
    }
}

impl View for RowOfTable {
    flui_view::__adopt_element!(flui_view::element::RenderElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.key.as_deref()
    }
}

flui_view::__adopter_entry!(RowOfTable, flui_view::element::RenderElement<RowOfTable>);

/// Where a row stands in its table, as far as the border asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The header, over `rows` rows.
    Header { rows: usize },
    /// A row of the data, of `rows`.
    Data {
        index: usize,
        rows: usize,
        under_header: bool,
    },
}

/// The part of the border of a whole table that the row at `place` draws, so that each line is
/// drawn once. The line under the header is the header's, which keeps it while it is stuck.
fn border_at(border: &TableBorder, place: Place) -> TableBorder {
    let (top, bottom, is_first, is_last) = match place {
        Place::Header { rows: 0 } => (border.top, border.bottom, true, true),
        Place::Header { .. } => (border.top, border.horizontal_inside, true, false),
        Place::Data {
            index,
            rows,
            under_header,
        } => {
            let is_first = index == 0 && !under_header;
            let is_last = index.checked_add(1) == Some(rows);
            let top = match index {
                0 if under_header => BorderSide::NONE,
                0 => border.top,
                _ => border.horizontal_inside,
            };
            let bottom = if is_last {
                border.bottom
            } else {
                BorderSide::NONE
            };
            (top, bottom, is_first, is_last)
        }
    };
    let mut border_radius = BorderRadius::ZERO;
    if is_first {
        border_radius.top_left = border.border_radius.top_left;
        border_radius.top_right = border.border_radius.top_right;
    }
    if is_last {
        border_radius.bottom_left = border.border_radius.bottom_left;
        border_radius.bottom_right = border.border_radius.bottom_right;
    }
    TableBorder {
        top,
        bottom,
        horizontal_inside: BorderSide::NONE,
        border_radius,
        ..*border
    }
}
