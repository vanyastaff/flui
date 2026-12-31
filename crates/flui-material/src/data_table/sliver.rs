//! [`SliverDataTable`]: a data table whose rows are built as the page shows them.

use std::cell::Cell;
use std::rc::Rc;

use flui_sdk::foundation::{CreationSite, TextDirection, ViewKey};
use flui_sdk::painting::styling::BoxDecoration;
use flui_sdk::rendering::TableCellVerticalAlignment;
use flui_sdk::view::EventOutcome;
use flui_sdk::view::handler::value_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    DecoratedSliver, Directionality, RowExtent, SliverTable, SliverTableController,
};

use super::table_look::{
    DEFAULT_DATA_ROW_HEIGHT, ResolvedDataTableStyle, SelectAll, TableLook, TableOptions,
};
use super::{DataCell, DataColumn, DataRow, RowSelectCallback, square_up};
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
/// - A row is 48 logical pixels tall, or as tall as the style says, and the table is not scrolled
///   sideways: the text of a cell or of a
///   heading that is too narrow for it ends in an ellipsis. Where the style lets a row be taller
///   than its least height, it is as tall as its tallest cell. A row that would have no height is
///   48 logical pixels tall.
/// - The columns are as wide as the first window of rows needs
///   ([`SliverTable`] says when they are measured again).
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
    /// `data_table_theme`.
    ///
    /// The rows pass under the heading, so it is opaque: its colour lies over the colour of the
    /// decoration, and that over the theme's surface. A gradient and an image of the decoration do
    /// not show through it, and a radius rounds the decoration and not the cells. The border of the
    /// decoration is drawn over the cells and takes no room from them.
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
    /// [`DataRow::selected`] and [`DataRow::on_select_changed`], from the data of the application. A
    /// row that cannot be selected has the colour of a disabled one, also when no other row can.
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
                is_selectable: self.selection.is_some(),
                is_lazy: true,
            },
            ctx,
        ));
        let style = &look.style;
        // The rows pass under the heading, so its colour lies over that of the table and the page.
        let decoration = style
            .decoration
            .as_ref()
            .map_or_else(BoxDecoration::new, |decoration| {
                decoration
                    .resolve_with(|| Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr))
            });
        let fill = decoration.color.filter(|_| decoration.gradient.is_none());
        let surface = Theme::of(ctx).color_scheme.surface;
        let heading = [fill, style.heading_row_color]
            .into_iter()
            .flatten()
            .fold(surface, |under, color| color.blend_over(under));
        let square = {
            let (columns, is_told) = (self.columns.len(), Rc::new(Cell::new(false)));
            move |mut row: DataRow| {
                if let Some(found) = square_up(&mut row, columns)
                    && !is_told.replace(true)
                {
                    tracing::warn!(
                        expected = columns,
                        found,
                        "SliverDataTable: a row does not have one cell per column; missing cells \
                         are empty and extra ones are dropped. Give every row one cell per column."
                    );
                }
                row
            }
        };
        let row = {
            let (look, row, square) = (Rc::clone(&look), Rc::clone(&self.row), square.clone());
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
        // The two are there without a decoration too: one that comes or goes keeps the rows.
        let (behind, border) = around_the_heading(decoration);
        look.limited(
            DecoratedSliver::new(border)
                .foreground()
                .child(DecoratedSliver::new(behind).child(table)),
        )
    }
}

/// What of `decoration` is drawn behind the table and what over it: the heading hides what is under
/// it, so the border is over it.
fn around_the_heading(decoration: BoxDecoration) -> (BoxDecoration, BoxDecoration) {
    let mut border = decoration.clone();
    border.color = None;
    border.gradient = None;
    border.image = None;
    border.box_shadow = None;
    let mut behind = decoration;
    // A shadow inside the box starts at the inner edge of the border.
    let shadows = behind.box_shadow.iter().flatten();
    if !shadows.into_iter().any(|shadow| shadow.inset) {
        behind.border = None;
    }
    (behind, border)
}

/// One height for all the rows, or as each needs between its least height and its most.
fn row_extent(style: &ResolvedDataTableStyle) -> RowExtent {
    let (least, most) = (style.data_row_min_height, style.data_row_max_height);
    if least == most {
        RowExtent::fixed(least)
    } else if least > 0.0 {
        RowExtent::content(least)
    } else {
        RowExtent::content(most.min(DEFAULT_DATA_ROW_HEIGHT))
    }
}
