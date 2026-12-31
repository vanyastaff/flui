//! [`DataTable`] and [`SliverDataTable`]: rows of data under column headings, with an optional
//! leading selection checkbox column.
//!
//! # Composition: per-cell `InkWell`, not a row-spanning ink responder
//!
//! A row-rect-spanning ink responder would walk up to the nearest
//! `RenderTable` to paint one splash across the whole row. FLUI's
//! `RenderTable` exposes no such row-rect query yet. This crate instead wraps each
//! selectable cell individually in [`crate::InkWell`] bound to the SAME toggle
//! callback — tapping any cell (or the checkbox's own padding) still fires
//! [`DataRow::on_select_changed`] with the same next value, but the overlay
//! fill is clipped to each cell's own bounds rather than spanning the row. A
//! named limitation, not a silent one.

use std::rc::Rc;

use flui_sdk::foundation::{CreationSite, ViewKey};
use flui_sdk::geometry::Axis;
use flui_sdk::painting::styling::{Color, DecorationGeometry};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::TableCellVerticalAlignment;
use flui_sdk::rendering::objects::TrackSize;
use flui_sdk::view::handler::{event_callback, value_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Container, ScrollView, SingleChildScrollView, SizedBox, Table, TableRow, WidgetStateProperty,
};

use crate::material::Material;
use crate::theme_data::DataTableThemeData;

mod sliver;
mod table_look;

pub use sliver::{RowSelection, SliverDataTable};
use table_look::{SelectAll, TableLook, TableOptions};

/// A row-selection toggle: fires with the row's next `selected` value.
/// `Rc`-based (owner-local, per ADR-0027), as [`InkWell`](crate::InkWell)'s own
/// callback shape.
type RowSelectCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>, bool)>;
/// A cell tap handler.
type CellTapCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>;
/// Gives the built row the key of its data.
type KeyedRow = Rc<dyn Fn(TableRow) -> TableRow>;
/// A resolved, per-state row/overlay color cascade.
type RowColorProperty = WidgetStateProperty<Option<Color>>;

/// Column configuration for a [`DataTable`].
///
/// Carries a [`label`](Self::new) and [`numeric`](Self::numeric) — see the
/// [`DataTable`]'s docs for the deferred tooltip, sort, mouse-cursor and
/// heading-alignment fields.
#[derive(Clone, Debug)]
pub struct DataColumn {
    label: BoxedView,
    numeric: bool,
    column_width: Option<TrackSize>,
}

impl DataColumn {
    /// A column headed by `label`, non-numeric, with the default
    /// intrinsic-width sizing (see [`DataTable`]'s docs).
    pub fn new(label: impl IntoView) -> Self {
        Self {
            label: label.into_view().boxed(),
            numeric: false,
            column_width: None,
        }
    }

    /// Marks this column's cell contents as numeric: aligned to the end edge
    /// of the ambient [`Directionality`](flui_sdk::widgets::Directionality) instead of its start edge, and
    /// excluded from the "only text column gets flex" heuristic.
    #[must_use]
    pub fn numeric(mut self, numeric: bool) -> Self {
        self.numeric = numeric;
        self
    }

    /// Overrides this column's width, bypassing the default intrinsic-width
    /// heuristic.
    #[must_use]
    pub fn column_width(mut self, width: TrackSize) -> Self {
        self.column_width = Some(width);
        self
    }
}

/// One cell's data within a [`DataRow`].
///
/// Carries a [`child`](Self::new) and an [`on_tap`](Self::on_tap) — see the
/// [`DataTable`]'s docs for the deferred placeholder, edit-icon and extra gesture
/// handler fields.
#[derive(Clone)]
pub struct DataCell {
    child: BoxedView,
    on_tap: Option<CellTapCallback>,
}

impl std::fmt::Debug for DataCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataCell")
            .field("has_on_tap", &self.on_tap.is_some())
            .finish_non_exhaustive()
    }
}

impl DataCell {
    /// A cell displaying `child`, with no tap handler — a tap instead falls
    /// through to the owning [`DataRow`]'s selection toggle, if any.
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            on_tap: None,
        }
    }

    /// Sets a tap handler for this specific cell. When present, it overrides
    /// the row's own selection-toggle tap for this cell only.
    #[must_use]
    #[track_caller]
    pub fn on_tap<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.on_tap = Some(event_callback(callback));
        self
    }
}

/// Row configuration and cell data for a [`DataTable`].
///
/// Carries [`cells`](Self::new), [`selected`](Self::selected), and
/// [`on_select_changed`](Self::on_select_changed) — see [`DataTable`]'s docs for
/// the deferred long-press, hover, color and mouse-cursor fields.
#[derive(Clone)]
pub struct DataRow {
    cells: Vec<DataCell>,
    selected: bool,
    on_select_changed: Option<RowSelectCallback>,
    key: Option<KeyedRow>,
}

impl std::fmt::Debug for DataRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataRow")
            .field("cell_count", &self.cells.len())
            .field("selected", &self.selected)
            .field("is_selectable", &self.on_select_changed.is_some())
            .finish_non_exhaustive()
    }
}

impl DataRow {
    /// A row of `cells`, unselected, with no selection handler (not
    /// selectable — no checkbox is shown for this row even when the table
    /// displays a checkbox column).
    pub fn new(cells: Vec<DataCell>) -> Self {
        Self {
            cells,
            selected: false,
            on_select_changed: None,
            key: None,
        }
    }

    /// Builder: the identity of the row in the data, so that a row that a sort or a filter moves
    /// keeps its state. See [`TableRow::key`].
    ///
    /// # Panics
    ///
    /// The table's build panics on a global key, as [`TableRow::key`] does.
    #[must_use]
    pub fn key(mut self, key: impl ViewKey + Clone + 'static) -> Self {
        self.key = Some(Rc::new(move |row: TableRow| row.key(key.clone())));
        self
    }

    /// Marks this row as currently selected.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Sets the selection-change handler, fired with the row's next
    /// `selected` value on a checkbox toggle or a row tap. Presence of a
    /// handler is what makes this row selectable — see [`DataTable`]'s
    /// "Selection" section.
    #[must_use]
    #[track_caller]
    pub fn on_select_changed<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>, bool) -> R + 'static,
    ) -> Self {
        self.on_select_changed = Some(value_callback(callback));
        self
    }
}

/// A Material Design data table: a heading row of [`DataColumn`] labels
/// above [`DataRow`]s of [`DataCell`]s, with an optional leading selection
/// checkbox column. Every row is built and laid out.
///
/// Take it for a table that is content: a handful of rows inside a card, sized by all of them. A
/// table longer than the window is a [`SliverDataTable`], which builds the rows near the window and
/// keeps the heading in sight.
///
/// See [`DataTable`]'s docs for the M3 default token table, the layout strategy,
/// and the named deferrals.
///
/// ```rust
/// use flui_material::{DataCell, DataColumn, DataRow, DataTable, Theme, ThemeData};
/// use flui_sdk::widgets::Text;
///
/// let table = DataTable::new(
///     vec![DataColumn::new(Text::new("Name")), DataColumn::new(Text::new("Age")).numeric(true)],
///     vec![DataRow::new(vec![
///         DataCell::new(Text::new("Ada")),
///         DataCell::new(Text::new("36")),
///     ])],
/// );
/// let _themed = Theme::new(ThemeData::light(), table);
/// ```
///
/// # M3 defaults
///
/// | Token | Value |
/// |---|---|
/// | heading row least height | `56.0` |
/// | horizontal margin | `24.0` |
/// | column spacing | `56.0` |
/// | divider thickness | `1.0` |
/// | data row least height | minimum interactive dimension, `48.0` |
/// | heading text style | `TextTheme.titleSmall` |
/// | data text style | `TextTheme.bodyMedium` |
/// | selected row color | `colorScheme.primary` @ `8%` opacity |
/// | checkbox width (checkbox column formula) | `18.0` |
///
/// There is no separate token-class layer (unlike the button family) — every
/// default above is a bare literal or a direct `TextTheme`/`ColorScheme` read.
/// The data row height default is `48.0`, not `52.0`; the heading text style
/// is `TextTheme.titleSmall`, not `labelLarge`.
///
/// # Layout: genuine per-column intrinsic sizing, not a fallback
///
/// `DataTable` lays out over [`flui_sdk::widgets::Table`] over `RenderTable`
/// with per-column intrinsic sizing, including
/// [`TrackSize::Intrinsic`] with its three-pass grow/shrink algorithm
/// (in `flui-objects/src/layout/tracks.rs`). The default heuristic: the single
/// non-numeric column (if there is exactly one) gets
/// `Intrinsic { flex: Some(1.0) }`, every other column gets
/// `Intrinsic { flex: None }`, and [`DataColumn::column_width`] overrides
/// either with any [`TrackSize`].
///
/// # Direction
///
/// The ambient [`Directionality`](flui_sdk::widgets::Directionality) orders the columns from its start edge, so the
/// checkbox column leads on the right in RTL, and each cell's padding and
/// alignment name the start and end edges rather than left and right.
///
/// # Room: rows grow, then the table scrolls
///
/// A cell's text wraps in its column and its row grows with it, at a larger text scale too, unless
/// [`DataTable::data_row_max_height`] or [`DataTable::heading_row_height`] says how tall a row is.
/// Once the columns are as narrow as their longest words and the table is still wider than its
/// room, it is scrolled sideways inside its decoration, and so is a table of fixed columns that do
/// not fit. Flutter 3.50.4's `DataTable` keeps its rows 48 high and leaves the scroll view around it
/// to the application. A [`TrackSize::Flex`] or a [`TrackSize::Fraction`] column takes a share of
/// the room and counts for nothing in the least width, whatever its text.
///
/// # Selection: tristate heading checkbox
///
/// The heading checkbox (shown when [`DataTable::show_checkbox_column`] is
/// `true` and at least one row carries [`DataRow::on_select_changed`]) is
/// checked when every selectable row is selected, unchecked when none are, and
/// indeterminate (`None`, tristate) when some but not all are.
/// [`DataTable::on_select_all`] overrides the fan-out; otherwise every
/// selectable row whose `selected` differs from the new value is toggled.
///
/// Assistive technology hears the heading checkbox as the ambient
/// [`WidgetsLocalizations::select_all_button_label`](flui_sdk::widgets::WidgetsLocalizations::select_all_button_label)
/// ("Select all") and each row's as
/// [`WidgetsLocalizations::select_row_label`](flui_sdk::widgets::WidgetsLocalizations::select_row_label)
/// with the row's 1-based place below the heading ("Select row 1"). Flutter 3.50.1's
/// `DataTable` leaves both unnamed (`_buildCheckbox`), so a reader announced a bare checkbox.
///
/// # Deferred (named, not silently dropped)
///
/// - **Sorting** — a sort column index and direction, per-column sort
///   callbacks, and the animated sort-arrow indicator. No `DataColumn` sort
///   surface ships in this crate.
/// - **Paginated tables** — a distinct widget, out of scope.
/// - **Editable cells** — an edit icon, a placeholder, and double-tap,
///   long-press, tap-down and tap-cancel handlers (only [`DataCell::on_tap`]
///   ships).
/// - **Per-row long-press/hover/mouse-cursor/color** — no per-row
///   override surface beyond `selected`/`on_select_changed` yet; a row's
///   background/overlay always resolves through the table-level
///   [`DataTable::data_row_color`] cascade.
/// - **Per-column tooltip, sort, mouse cursor and heading alignment** —
///   tied to the deferred sort feature.
/// - **`DataTable` border and clip behavior** — the table always composes
///   with no clip and no `TableBorder`.
/// - **Sticky headers**: a `DataTable` never scrolls independently of its
///   heading row; the heading of a [`SliverDataTable`] stays in sight.
/// - **Dense/`VisualDensity`** — no consumer wired to this crate yet,
///   matching every other selection control in this crate.
#[derive(Clone, StatelessView)]
pub struct DataTable {
    columns: Rc<[DataColumn]>,
    rows: Vec<DataRow>,
    on_select_all: Option<RowSelectCallback>,
    show_checkbox_column: bool,
    show_bottom_border: bool,
    /// The overrides of this table, over the theme's.
    style: DataTableThemeData,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for DataTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataTable")
            .field("column_count", &self.columns.len())
            .field("row_count", &self.rows.len())
            .field("show_checkbox_column", &self.show_checkbox_column)
            .finish_non_exhaustive()
    }
}

impl DataTable {
    /// A table of `columns` headings above `rows` of data, with every style
    /// override falling through to the M3 defaults (see [`DataTable`]'s
    /// token table).
    ///
    /// A row that does not match `columns` in length is squared up here —
    /// padded with empty cells, extras dropped — with a warning naming the
    /// lengths involved.
    ///
    /// It used to be a `debug_assert!` on [`build`](StatelessView::build),
    /// which meant a release build walked straight into `row.cells[col_index]`
    /// and panicked with an index-out-of-bounds instead. Repairing rather than
    /// rejecting is this library's rule for caller configuration.
    #[track_caller]
    pub fn new(columns: Vec<DataColumn>, mut rows: Vec<DataRow>) -> Self {
        let expected = columns.len();
        let found: Vec<usize> = rows
            .iter_mut()
            .filter_map(|row| square_up(row, expected))
            .collect();
        if !found.is_empty() {
            tracing::warn!(
                expected,
                ?found,
                "DataTable: the rows do not all have one cell per column; short rows \
                 are padded with empty cells and extra cells are dropped. Give every \
                 row one cell per column."
            );
        }
        Self {
            columns: columns.into(),
            rows,
            on_select_all: None,
            show_checkbox_column: true,
            show_bottom_border: false,
            style: DataTableThemeData::default(),
            site: CreationSite::here(),
        }
    }

    /// Overrides the heading checkbox's "select/clear all" fan-out; without
    /// it, every selectable row's own handler is called directly.
    #[must_use]
    #[track_caller]
    pub fn on_select_all<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>, bool) -> R + 'static,
    ) -> Self {
        self.on_select_all = Some(value_callback(callback));
        self
    }

    /// Whether a leading checkbox column is displayed when at least one row
    /// is selectable. Defaults to `true`.
    #[must_use]
    pub fn show_checkbox_column(mut self, show: bool) -> Self {
        self.show_checkbox_column = show;
        self
    }

    /// Whether every row (including the heading row) paints a bottom
    /// divider instead of the default top divider on rows after the first.
    /// Defaults to `false`.
    #[must_use]
    pub fn show_bottom_border(mut self, show: bool) -> Self {
        self.show_bottom_border = show;
        self
    }

    /// Overrides the table's background/border decoration.
    #[must_use]
    pub fn decoration(mut self, decoration: impl Into<DecorationGeometry>) -> Self {
        self.style.decoration = Some(decoration.into());
        self
    }

    /// Overrides the data rows' background color, per state.
    #[must_use]
    pub fn data_row_color(mut self, color: RowColorProperty) -> Self {
        self.style.data_row_color = Some(color);
        self
    }

    /// Overrides each data row's minimum height.
    #[must_use]
    pub fn data_row_min_height(mut self, height: f64) -> Self {
        self.style.data_row_min_height = Some(height);
        self
    }

    /// Overrides each data row's maximum height. Without one a row is as tall as its tallest cell.
    #[must_use]
    pub fn data_row_max_height(mut self, height: f64) -> Self {
        self.style.data_row_max_height = Some(height);
        self
    }

    /// Overrides the data cells' text style.
    #[must_use]
    pub fn data_text_style(mut self, style: TextStyle) -> Self {
        self.style.data_text_style = Some(style);
        self
    }

    /// Overrides the heading row's background color, per state.
    #[must_use]
    pub fn heading_row_color(mut self, color: RowColorProperty) -> Self {
        self.style.heading_row_color = Some(color);
        self
    }

    /// Overrides the heading row's height. Without one it is as tall as its tallest label, and at
    /// least `56.0`.
    #[must_use]
    pub fn heading_row_height(mut self, height: f64) -> Self {
        self.style.heading_row_height = Some(height);
        self
    }

    /// Overrides the heading cells' text style.
    #[must_use]
    pub fn heading_text_style(mut self, style: TextStyle) -> Self {
        self.style.heading_text_style = Some(style);
        self
    }

    /// Overrides the margin between the table's edges and the first/last
    /// column's content.
    #[must_use]
    pub fn horizontal_margin(mut self, margin: f64) -> Self {
        self.style.horizontal_margin = Some(margin);
        self
    }

    /// Overrides the margin between adjacent data columns.
    #[must_use]
    pub fn column_spacing(mut self, spacing: f64) -> Self {
        self.style.column_spacing = Some(spacing);
        self
    }

    /// Overrides the divider thickness painted between rows.
    #[must_use]
    pub fn divider_thickness(mut self, thickness: f64) -> Self {
        self.style.divider_thickness = Some(thickness);
        self
    }

    /// Overrides the margin around the leading selection checkbox.
    #[must_use]
    pub fn checkbox_horizontal_margin(mut self, margin: f64) -> Self {
        self.style.checkbox_horizontal_margin = Some(margin);
        self
    }
}

/// Whether every selectable row is selected (`all_checked`) and whether some
/// but not all are (`some_checked`, driving the heading checkbox's
/// indeterminate tristate).
fn selection_summary(rows: &[DataRow]) -> (bool, bool) {
    let mut selectable_count = 0usize;
    let mut checked_count = 0usize;
    for row in rows {
        if row.on_select_changed.is_some() {
            selectable_count += 1;
            if row.selected {
                checked_count += 1;
            }
        }
    }
    let all_checked = selectable_count > 0 && checked_count == selectable_count;
    let any_checked = checked_count > 0;
    let some_checked = any_checked && !all_checked;
    (all_checked, some_checked)
}

/// Makes `row` exactly `columns` cells long, padding with empty cells and dropping extras. Answers
/// how many it had when that is another number.
fn square_up(row: &mut DataRow, columns: usize) -> Option<usize> {
    let found = row.cells.len();
    row.cells
        .resize_with(columns, || DataCell::new(SizedBox::shrink()));
    (found != columns).then_some(found)
}

impl StatelessView for DataTable {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let any_row_selectable = self.rows.iter().any(|row| row.on_select_changed.is_some());
        let has_checkboxes = self.show_checkbox_column && any_row_selectable;
        let look = TableLook::read(
            &TableOptions {
                columns: &self.columns,
                style: &self.style,
                show_bottom_border: self.show_bottom_border,
                has_checkboxes,
                is_selectable: any_row_selectable,
                is_lazy: false,
            },
            ctx,
        );
        let select_all = has_checkboxes.then(|| self.select_all());
        let heading = look.heading(select_all, look.style.heading_row_color, ctx);
        let rows = self.rows.iter().enumerate();
        let rows = std::iter::once(heading)
            .chain(rows.map(|(index, row)| look.row(index, row)))
            .collect();
        let table = Table::new(rows)
            .column_widths(look.tracks().into_iter().enumerate())
            // Each cell is as tall as its row, so a tap anywhere in the row lands on one.
            .default_vertical_alignment(TableCellVerticalAlignment::IntrinsicHeight);

        let material = Material::new().color(Color::TRANSPARENT).child(table);
        let mut container = Container::new();
        if let Some(decoration) = look.style.decoration {
            container = container.decoration(decoration);
        }
        // Its text wraps in the room it is given, and past the least width of its columns it is
        // scrolled inside its decoration.
        let scrolled = SingleChildScrollView::new()
            .scroll_direction(Axis::Horizontal)
            .wraps_first(true)
            .child(material);
        container.child(scrolled)
    }
}

impl DataTable {
    /// The heading checkbox by what the rows say, which it toggles itself without a handler.
    fn select_all(&self) -> SelectAll {
        let (all_checked, some_checked) = selection_summary(&self.rows);
        let handler = self.on_select_all.clone();
        let selectable = self.rows.iter().filter_map(|row| {
            let handler = row.on_select_changed.clone()?;
            Some((row.selected, handler))
        });
        let rows: Vec<(bool, RowSelectCallback)> = match handler {
            Some(_) => Vec::new(),
            None => selectable.collect(),
        };
        SelectAll {
            checked: (!some_checked).then_some(all_checked),
            on_change: Rc::new(move |ctx, next| {
                let effective = some_checked || next.unwrap_or(false);
                if let Some(handler) = &handler {
                    handler(ctx, effective);
                    return;
                }
                for (selected, handler) in &rows {
                    if *selected != effective {
                        handler(ctx, effective);
                    }
                }
            }),
        }
    }
}
