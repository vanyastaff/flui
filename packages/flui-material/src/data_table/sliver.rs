//! [`SliverDataTable`]: a data table whose rows are built as the page shows them.

use std::rc::Rc;

use flui_sdk::foundation::{CreationSite, ViewKey};
use flui_sdk::rendering::TableCellVerticalAlignment;
use flui_sdk::view::EventOutcome;
use flui_sdk::view::handler::value_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{DecoratedSliver, RowExtent, SliverTable, SliverTableController};

use super::table_look::{
    DEFAULT_DATA_ROW_HEIGHT, ResolvedDataTableStyle, SelectAll, TableLook, TableOptions,
};
use super::{DataCell, DataColumn, DataRow, RowSelectCallback, square_up_rows};
use crate::theme::Theme;
use crate::theme_data::DataTableThemeData;

/// How many rows of a [`SliverDataTable`] are selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a set of rows is empty, whole or neither"
)]
pub enum RowSelection {
    /// No row.
    None,
    /// Some rows, and not all of them.
    Some,
    /// Every row that can be.
    All,
}

/// What the caller asks of the [`SliverTable`] that the rows are laid out by.
type Configure = Rc<dyn Fn(SliverTable) -> SliverTable>;

/// A Material Design data table among the slivers of a page: the rows near the window are built, and
/// the heading stays at the leading edge while a row of the table shows.
///
/// Take it for a table that is longer than the window: it costs a frame what the window shows,
/// whatever the number of rows. [`DataTable`](crate::DataTable) is for a table that is content: a
/// handful of rows inside a card, sized by all of them.
///
/// The columns, the cells and the look are [`DataTable`](crate::DataTable)'s, with these differences:
///
/// - A row is 48 logical pixels tall, or as tall as the style says, and the text of a cell that is
///   too narrow for it ends in an ellipsis. Where the style lets a row be taller than its least
///   height, it is as tall as its tallest cell.
/// - The columns are as wide as the first window of rows needs
///   ([`SliverTable`](flui_sdk::widgets::SliverTable) says when they are measured again).
///   [`widest`](Self::widest) names wider values of rows that come later.
/// - Not every row is built, so the application says what the heading checkbox shows, by
///   [`selection`](Self::selection), and selects them all, by [`on_select_all`](Self::on_select_all).
///
/// ```rust
/// use flui_material::{DataCell, DataColumn, DataRow, SliverDataTable};
/// use flui_sdk::widgets::{CustomScrollView, Text};
///
/// let columns = vec![DataColumn::new(Text::new("Order")), DataColumn::new(Text::new("Total")).numeric(true)];
/// let orders = SliverDataTable::new(columns, 3_000, |index| {
///     let (order, total) = (format!("#{}", 1_000 + index), format!("{}.00", 5 + index % 90));
///     DataRow::new(vec![DataCell::new(Text::new(order)), DataCell::new(Text::new(total))])
/// });
/// let _page = CustomScrollView::new((orders,));
/// ```
#[derive(Clone, StatelessView)]
pub struct SliverDataTable {
    columns: Rc<[DataColumn]>,
    row_count: usize,
    row: Rc<dyn Fn(usize) -> DataRow>,
    style: DataTableThemeData,
    show_bottom_border: bool,
    selection: Option<RowSelection>,
    on_select_all: Option<RowSelectCallback>,
    widest: Option<Vec<DataCell>>,
    configure: Vec<Configure>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for SliverDataTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverDataTable")
            .field("column_count", &self.columns.len())
            .field("row_count", &self.row_count)
            .field("selection", &self.selection)
            .finish_non_exhaustive()
    }
}

impl SliverDataTable {
    /// `row_count` rows under the headings of `columns`. `row` builds the row at an index below the
    /// count. One whose cells do not match the columns in number is squared up, with a warning in the
    /// log.
    #[track_caller]
    pub fn new(
        columns: Vec<DataColumn>,
        row_count: usize,
        row: impl Fn(usize) -> DataRow + 'static,
    ) -> Self {
        Self {
            columns: columns.into(),
            row_count,
            row: Rc::new(row),
            style: DataTableThemeData::default(),
            show_bottom_border: false,
            selection: None,
            on_select_all: None,
            widest: None,
            configure: Vec::new(),
            site: CreationSite::here(),
        }
    }

    /// Builder: heights, margins, colours and text styles, each over the one of the theme's
    /// `data_table_theme`. A heading with no colour is on the theme's surface, as the rows pass under
    /// it.
    #[must_use]
    pub fn style(mut self, style: DataTableThemeData) -> Self {
        self.style = style;
        self
    }

    /// Builder: whether every row, the heading included, has its divider below it, and not above every
    /// row after the first.
    #[must_use]
    pub fn show_bottom_border(mut self, show: bool) -> Self {
        self.show_bottom_border = show;
        self
    }

    /// Builder: gives every row a checkbox, and the heading one that shows `selection` when there is
    /// an [`on_select_all`](Self::on_select_all) to answer it. A row is selected by
    /// [`DataRow::selected`] and [`DataRow::on_select_changed`], from the data of the application.
    #[must_use]
    pub fn selection(mut self, selection: RowSelection) -> Self {
        self.selection = Some(selection);
        self
    }

    /// Builder: selects every row, or with `false` none, when the checkbox of the heading is tapped.
    #[must_use]
    #[track_caller]
    pub fn on_select_all<R: EventOutcome>(
        mut self,
        callback: impl Fn(&mut EventContext<'_>, bool) -> R + 'static,
    ) -> Self {
        self.on_select_all = Some(value_callback(callback));
        self
    }

    /// Builder: one cell for each column, from the row where it is widest. They are measured and
    /// never shown ([`SliverTable::widest`]).
    #[must_use]
    pub fn widest(mut self, cells: Vec<DataCell>) -> Self {
        self.widest = Some(cells);
        self
    }

    /// Builder: the version of the data. The columns are measured again when it is not equal to the
    /// one before, as they are when the look of the table changes.
    #[must_use]
    pub fn measured_by(self, inputs: impl PartialEq + 'static) -> Self {
        let inputs = Rc::new(inputs);
        self.configured(move |table| table.measured_by(Rc::clone(&inputs)))
    }

    /// Builder: where the row that carries a [`key`](DataRow::key) is in the data now
    /// ([`SliverTable::find_index_by_key`]).
    #[must_use]
    pub fn find_index_by_key(self, find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static) -> Self {
        let find = Rc::new(find);
        self.configured(move |table| {
            let find = Rc::clone(&find);
            table.find_index_by_key(move |key| find(key))
        })
    }

    /// Builder: whether the keyboard reaches the rows ([`SliverTable::focusable`]).
    #[must_use]
    pub fn focusable(self, focusable: bool) -> Self {
        self.configured(move |table| table.focusable(focusable))
    }

    /// Builder: what takes the page to a row by its index.
    #[must_use]
    pub fn controller(self, controller: SliverTableController) -> Self {
        self.configured(move |table| table.controller(controller.clone()))
    }

    /// Builder: the name of the table for assistive technology ([`SliverTable::semantics_label`]).
    #[must_use]
    pub fn semantics_label(self, label: impl Into<std::sync::Arc<str>>) -> Self {
        let label: std::sync::Arc<str> = label.into();
        self.configured(move |table| table.semantics_label(std::sync::Arc::clone(&label)))
    }

    fn configured(mut self, configure: impl Fn(SliverTable) -> SliverTable + 'static) -> Self {
        self.configure.push(Rc::new(configure));
        self
    }

    /// The checkbox of the heading, which only a handler can answer.
    fn select_all(&self) -> Option<SelectAll> {
        let (selection, handler) = (self.selection?, self.on_select_all.clone()?);
        Some(SelectAll {
            checked: match selection {
                RowSelection::None => Some(false),
                RowSelection::Some => None,
                RowSelection::All => Some(true),
            },
            on_change: Rc::new(move |ctx, _| handler(ctx, selection != RowSelection::All)),
        })
    }
}

impl StatelessView for SliverDataTable {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let look = Rc::new(TableLook::read(
            &TableOptions {
                columns: &self.columns,
                style: &self.style,
                show_bottom_border: self.show_bottom_border,
                has_checkboxes: self.selection.is_some(),
                cuts_text: true,
            },
            ctx,
        ));
        let style = &look.style;
        let heading = style.heading_row_color;
        let surface = Theme::of(ctx).color_scheme.surface;
        let heading = heading.map_or(surface, |color| color.blend_over(surface));
        let square = {
            let columns = self.columns.len();
            move |mut row: DataRow| {
                square_up_rows(std::slice::from_mut(&mut row), columns);
                row
            }
        };
        let row = {
            let (look, row) = (Rc::clone(&look), Rc::clone(&self.row));
            move |index| look.row(index, &square(row(index)))
        };
        let mut table = SliverTable::new(look.tracks(), row_extent(style), self.row_count, row)
            .vertical_alignment(TableCellVerticalAlignment::Middle)
            .header(look.heading(self.select_all(), Some(heading), ctx))
            .measured_by((
                (
                    style.data_text_style.clone(),
                    style.heading_text_style.clone(),
                ),
                (style.horizontal_margin, style.column_spacing),
                (style.checkbox_margin_is_set, self.selection.is_some()),
            ));
        if let Some(cells) = &self.widest {
            table = table.widest(look.row(0, &square(DataRow::new(cells.clone()))));
        }
        let table = self
            .configure
            .iter()
            .fold(table, |table, configure| configure(table));
        match style.decoration.clone() {
            Some(decoration) => DecoratedSliver::new(decoration).child(table).boxed(),
            None => table.boxed(),
        }
    }
}

/// One height for all the rows, or as each needs between its least height and its most. Rows of no
/// height at all are as tall as by default.
fn row_extent(style: &ResolvedDataTableStyle) -> RowExtent {
    let (least, most) = (style.data_row_min_height, style.data_row_max_height);
    if least < most {
        let estimate = most.min(DEFAULT_DATA_ROW_HEIGHT);
        RowExtent::content(if least > 0.0 { least } else { estimate })
    } else if least > 0.0 {
        RowExtent::fixed(least)
    } else {
        RowExtent::fixed(DEFAULT_DATA_ROW_HEIGHT)
    }
}
