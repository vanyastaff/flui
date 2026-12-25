//! [`DataTable`] — a tabular data display with an optional leading
//! selection checkbox column.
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

use flui_sdk::foundation::{CreationSite, TextDirection};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::painting::{Alignment, AlignmentDirectional};
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::TableCellVerticalAlignment;
use flui_sdk::rendering::objects::TrackSize;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::handler::{event_callback, value_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, Container, DefaultTextStyle, Directionality, Padding, Semantics, SizedBox, Table,
    TableCell, TableRow, WidgetState, WidgetStateProperty, WidgetStates, WidgetsLocalizations,
};

use crate::ambient_strings::localized;
use crate::checkbox::{CHECKBOX_EDGE_SIZE, Checkbox};
use crate::color_scheme::ColorScheme;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The default heading row height.
const DEFAULT_HEADING_ROW_HEIGHT: f64 = 56.0;
/// The default horizontal margin.
const DEFAULT_HORIZONTAL_MARGIN: f64 = 24.0;
/// The default column spacing.
const DEFAULT_COLUMN_SPACING: f64 = 56.0;
/// The default divider thickness.
const DEFAULT_DIVIDER_THICKNESS: f64 = 1.0;
/// The minimum interactive dimension (`48.0`) — the data row min/max height
/// default. NOT `52.0`.
const DEFAULT_DATA_ROW_HEIGHT: f64 = 48.0;
/// The selected-row default color's opacity: `colorScheme.primary` at `0.08`.
const SELECTED_ROW_OPACITY: f64 = 0.08;

/// A row-selection toggle: fires with the row's next `selected` value.
/// `Rc`-based (owner-local, per ADR-0027) — matches [`InkWell`]'s own
/// callback shape.
type RowSelectCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>, bool)>;
/// A cell tap handler.
type CellTapCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>;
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
    /// of the ambient [`Directionality`] instead of its start edge, and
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
        }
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
/// checkbox column.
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
/// | heading row height | `56.0` |
/// | horizontal margin | `24.0` |
/// | column spacing | `56.0` |
/// | divider thickness | `1.0` |
/// | data row min/max height | minimum interactive dimension, `48.0` |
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
/// The ambient [`Directionality`] orders the columns from its start edge, so the
/// checkbox column leads on the right in RTL, and each cell's padding and
/// alignment name the start and end edges rather than left and right.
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
/// [`WidgetsLocalizations::select_all_button_label`]
/// ("Select all") and each row's as
/// [`WidgetsLocalizations::select_row_label`]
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
/// - **Sticky headers** — a `DataTable` never scrolls independently of its
///   heading row; this is a property of whatever scrolls a `DataTable`, not
///   of the widget itself.
/// - **Dense/`VisualDensity`** — no consumer wired to this crate yet,
///   matching every other selection control in this crate.
#[derive(Clone, StatelessView)]
pub struct DataTable {
    columns: Vec<DataColumn>,
    rows: Vec<DataRow>,
    on_select_all: Option<RowSelectCallback>,
    show_checkbox_column: bool,
    show_bottom_border: bool,
    decoration: Option<BoxDecoration>,
    data_row_color: Option<RowColorProperty>,
    data_row_min_height: Option<f64>,
    data_row_max_height: Option<f64>,
    data_text_style: Option<TextStyle>,
    heading_row_color: Option<RowColorProperty>,
    heading_row_height: Option<f64>,
    heading_text_style: Option<TextStyle>,
    horizontal_margin: Option<f64>,
    column_spacing: Option<f64>,
    divider_thickness: Option<f64>,
    checkbox_horizontal_margin: Option<f64>,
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
    pub fn new(columns: Vec<DataColumn>, rows: Vec<DataRow>) -> Self {
        let rows = square_up_rows(rows, columns.len());
        Self {
            columns,
            rows,
            on_select_all: None,
            show_checkbox_column: true,
            show_bottom_border: false,
            decoration: None,
            data_row_color: None,
            data_row_min_height: None,
            data_row_max_height: None,
            data_text_style: None,
            heading_row_color: None,
            heading_row_height: None,
            heading_text_style: None,
            horizontal_margin: None,
            column_spacing: None,
            divider_thickness: None,
            checkbox_horizontal_margin: None,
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
    pub fn decoration(mut self, decoration: BoxDecoration) -> Self {
        self.decoration = Some(decoration);
        self
    }

    /// Overrides the data rows' background color, per state.
    #[must_use]
    pub fn data_row_color(mut self, color: RowColorProperty) -> Self {
        self.data_row_color = Some(color);
        self
    }

    /// Overrides each data row's minimum height.
    #[must_use]
    pub fn data_row_min_height(mut self, height: f64) -> Self {
        self.data_row_min_height = Some(height);
        self
    }

    /// Overrides each data row's maximum height.
    #[must_use]
    pub fn data_row_max_height(mut self, height: f64) -> Self {
        self.data_row_max_height = Some(height);
        self
    }

    /// Overrides the data cells' text style.
    #[must_use]
    pub fn data_text_style(mut self, style: TextStyle) -> Self {
        self.data_text_style = Some(style);
        self
    }

    /// Overrides the heading row's background color, per state.
    #[must_use]
    pub fn heading_row_color(mut self, color: RowColorProperty) -> Self {
        self.heading_row_color = Some(color);
        self
    }

    /// Overrides the heading row's height.
    #[must_use]
    pub fn heading_row_height(mut self, height: f64) -> Self {
        self.heading_row_height = Some(height);
        self
    }

    /// Overrides the heading cells' text style.
    #[must_use]
    pub fn heading_text_style(mut self, style: TextStyle) -> Self {
        self.heading_text_style = Some(style);
        self
    }

    /// Overrides the margin between the table's edges and the first/last
    /// column's content.
    #[must_use]
    pub fn horizontal_margin(mut self, margin: f64) -> Self {
        self.horizontal_margin = Some(margin);
        self
    }

    /// Overrides the margin between adjacent data columns.
    #[must_use]
    pub fn column_spacing(mut self, spacing: f64) -> Self {
        self.column_spacing = Some(spacing);
        self
    }

    /// Overrides the divider thickness painted between rows.
    #[must_use]
    pub fn divider_thickness(mut self, thickness: f64) -> Self {
        self.divider_thickness = Some(thickness);
        self
    }

    /// Overrides the margin around the leading selection checkbox.
    #[must_use]
    pub fn checkbox_horizontal_margin(mut self, margin: f64) -> Self {
        self.checkbox_horizontal_margin = Some(margin);
        self
    }
}

// =============================================================================
// Style resolution — widget -> theme -> M3 default, pure and unit-testable
// (mirrors `crate::divider::resolve_style`).
// =============================================================================

/// [`DataTable`]'s theme-resolved geometry/color/text-style — see
/// [`resolve_style`]'s doc comment for the cascade.
struct ResolvedDataTableStyle {
    decoration: Option<BoxDecoration>,
    /// The widget/theme `dataRowColor` override cascade — `None` when
    /// neither tier set one (distinct from "resolves to no color for these
    /// states", which is `Some` wrapping a property that itself returns
    /// `None`). Used BOTH for each row's background (with the M3 selected-row
    /// default layered under it) and for the row `InkWell`'s overlay color
    /// (WITHOUT that default — see [`DataTable`]'s docs' overlay note).
    data_row_color: Option<RowColorProperty>,
    /// The M3 default row-color resolver: `Selected` -> `primary@8%`, else
    /// no color. Always present (unlike `data_row_color`).
    default_row_color: RowColorProperty,
    data_row_min_height: f64,
    data_row_max_height: f64,
    data_text_style: TextStyle,
    /// The heading row's resolved background color — pre-resolved against
    /// the empty state set (a heading row has no per-state variation).
    heading_row_color: Option<Color>,
    heading_row_height: f64,
    heading_text_style: TextStyle,
    horizontal_margin: f64,
    column_spacing: f64,
    divider_thickness: f64,
    checkbox_margin_start: f64,
    checkbox_margin_end: f64,
    checkbox_margin_is_set: bool,
}

/// Resolves the M3 `DataTable` defaults through the widget -> theme ->
/// default cascade, per field: the widget's own value wins over the theme's,
/// which wins over the constant default.
fn resolve_style(widget: &DataTable, theme: &ThemeData) -> ResolvedDataTableStyle {
    let table_theme = theme.data_table_theme.as_ref();

    let sanitize = |raw: f64, fallback: f64| {
        if raw.is_finite() && raw >= 0.0 {
            raw
        } else {
            fallback
        }
    };
    let horizontal_margin = sanitize(
        widget
            .horizontal_margin
            .or_else(|| table_theme.and_then(|t| t.horizontal_margin))
            .unwrap_or(DEFAULT_HORIZONTAL_MARGIN),
        DEFAULT_HORIZONTAL_MARGIN,
    );
    let checkbox_horizontal_margin = widget
        .checkbox_horizontal_margin
        .or_else(|| table_theme.and_then(|t| t.checkbox_horizontal_margin))
        .filter(|v| v.is_finite() && *v >= 0.0);
    let checkbox_margin_start = checkbox_horizontal_margin.unwrap_or(horizontal_margin);
    let checkbox_margin_end = checkbox_horizontal_margin.unwrap_or(horizontal_margin / 2.0);
    let column_spacing = sanitize(
        widget
            .column_spacing
            .or_else(|| table_theme.and_then(|t| t.column_spacing))
            .unwrap_or(DEFAULT_COLUMN_SPACING),
        DEFAULT_COLUMN_SPACING,
    );
    let divider_thickness = sanitize(
        widget
            .divider_thickness
            .or_else(|| table_theme.and_then(|t| t.divider_thickness))
            .unwrap_or(DEFAULT_DIVIDER_THICKNESS),
        DEFAULT_DIVIDER_THICKNESS,
    );
    let raw_heading_height = widget
        .heading_row_height
        .or_else(|| table_theme.and_then(|t| t.heading_row_height))
        .unwrap_or(DEFAULT_HEADING_ROW_HEIGHT);
    let heading_row_height = if raw_heading_height.is_finite() && raw_heading_height >= 0.0 {
        raw_heading_height
    } else {
        DEFAULT_HEADING_ROW_HEIGHT
    };
    let raw_min_height = widget
        .data_row_min_height
        .or_else(|| table_theme.and_then(|t| t.data_row_min_height))
        .unwrap_or(DEFAULT_DATA_ROW_HEIGHT);
    let data_row_min_height = if raw_min_height.is_finite() && raw_min_height >= 0.0 {
        raw_min_height
    } else {
        DEFAULT_DATA_ROW_HEIGHT
    };
    let raw_max_height = widget
        .data_row_max_height
        .or_else(|| table_theme.and_then(|t| t.data_row_max_height))
        .unwrap_or(DEFAULT_DATA_ROW_HEIGHT);
    let data_row_max_height = if !raw_max_height.is_nan() && raw_max_height >= 0.0 {
        raw_max_height.max(data_row_min_height)
    } else {
        DEFAULT_DATA_ROW_HEIGHT.max(data_row_min_height)
    };
    let heading_text_style = widget
        .heading_text_style
        .clone()
        .or_else(|| table_theme.and_then(|t| t.heading_text_style.clone()))
        .unwrap_or_else(|| theme.text_theme.title_small.clone().unwrap_or_default());
    let data_text_style = widget
        .data_text_style
        .clone()
        .or_else(|| table_theme.and_then(|t| t.data_text_style.clone()))
        .unwrap_or_else(|| theme.text_theme.body_medium.clone().unwrap_or_default());
    let decoration = widget
        .decoration
        .clone()
        .or_else(|| table_theme.and_then(|t| t.decoration.clone()));

    let data_row_color = widget
        .data_row_color
        .clone()
        .or_else(|| table_theme.and_then(|t| t.data_row_color.clone()));
    let heading_row_color_property = widget
        .heading_row_color
        .clone()
        .or_else(|| table_theme.and_then(|t| t.heading_row_color.clone()));

    let default_row_color = default_row_color(theme.color_scheme.primary);
    let heading_row_color = heading_row_color_property
        .as_ref()
        .and_then(|property| property.resolve(&WidgetStates::NONE))
        .or_else(|| default_row_color.resolve(&WidgetStates::NONE));

    ResolvedDataTableStyle {
        decoration,
        data_row_color,
        default_row_color,
        data_row_min_height,
        data_row_max_height,
        data_text_style,
        heading_row_color,
        heading_row_height,
        heading_text_style,
        horizontal_margin,
        column_spacing,
        divider_thickness,
        checkbox_margin_start,
        checkbox_margin_end,
        checkbox_margin_is_set: checkbox_horizontal_margin.is_some(),
    }
}

/// The M3 default row-color resolver: selected rows tint `primary` at
/// [`SELECTED_ROW_OPACITY`], every other state resolves to no color.
fn default_row_color(primary: Color) -> RowColorProperty {
    WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
        if states.contains_state(WidgetState::Selected) {
            Some(primary.with_opacity(SELECTED_ROW_OPACITY))
        } else {
            None
        }
    })
}

/// A data row's resolved background color for `states`: the widget/theme
/// `data_row_color` cascade if it resolves to a color for these states, else
/// `default_row_color` — this is the value `build` passes as
/// [`row_decoration`]'s `color` argument for every data row.
fn resolve_row_color(
    data_row_color: Option<&RowColorProperty>,
    default_row_color: &RowColorProperty,
    states: WidgetStates,
) -> Option<Color> {
    data_row_color
        .and_then(|property| property.resolve(&states))
        .or_else(|| default_row_color.resolve(&states))
}

/// The active [`WidgetStates`] for a data row: `Selected` when the row is
/// selected, `Disabled` when at least one row in the table is selectable but
/// this one is not.
fn row_states(selected: bool, is_disabled: bool) -> WidgetStates {
    let mut states = WidgetStates::NONE;
    if selected {
        states = states.with_state(WidgetState::Selected);
    }
    if is_disabled {
        states = states.with_state(WidgetState::Disabled);
    }
    states
}

// =============================================================================
// Column-width / layout resolution — pure and unit-testable.
// =============================================================================

/// The index of `columns`' only non-numeric column, or `None` when there
/// are zero or more than one.
fn only_text_column(columns: &[DataColumn]) -> Option<usize> {
    let mut result = None;
    for (index, column) in columns.iter().enumerate() {
        if !column.numeric {
            if result.is_some() {
                return None;
            }
            result = Some(index);
        }
    }
    result
}

/// The [`TrackSize`] for `column`: its own override if set, else the
/// default heuristic — `Intrinsic { flex: Some(1.0) }` for the sole
/// non-numeric column, `Intrinsic { flex: None }` otherwise.
fn column_table_width(
    column: &DataColumn,
    index: usize,
    only_text_column: Option<usize>,
) -> TrackSize {
    if let Some(width) = column.column_width.clone() {
        width
    } else if Some(index) == only_text_column {
        TrackSize::Intrinsic { flex: Some(1.0) }
    } else {
        TrackSize::Intrinsic { flex: None }
    }
}

/// The checkbox column's fixed width: margin + [`CHECKBOX_EDGE_SIZE`] +
/// margin.
fn checkbox_column_width(margin_start: f64, margin_end: f64) -> f64 {
    margin_start + CHECKBOX_EDGE_SIZE + margin_end
}

/// Horizontal insets of `start` and `end` on the reading edges of `direction`.
fn horizontal_insets(start: f64, end: f64, direction: TextDirection) -> EdgeInsets {
    match direction {
        TextDirection::Rtl => EdgeInsets::new(0.0, start, 0.0, end),
        TextDirection::Ltr => EdgeInsets::new(0.0, end, 0.0, start),
    }
}

/// A cell's content alignment: vertically centered against the end edge of
/// `direction` when `numeric`, else against its start edge.
fn cell_alignment(numeric: bool, direction: TextDirection) -> Alignment {
    let alignment = if numeric {
        AlignmentDirectional::CENTER_END
    } else {
        AlignmentDirectional::CENTER_START
    };
    alignment.resolve(direction)
}

/// A data column's cell padding at `data_column_index` (0-based, excluding
/// any leading checkbox column), with its start inset on the reading start of
/// `direction`.
fn cell_padding(
    data_column_index: usize,
    column_count: usize,
    display_checkbox_column: bool,
    checkbox_margin_is_set: bool,
    horizontal_margin: f64,
    column_spacing: f64,
    direction: TextDirection,
) -> EdgeInsets {
    let start = if data_column_index == 0 {
        if display_checkbox_column && !checkbox_margin_is_set {
            horizontal_margin / 2.0
        } else {
            horizontal_margin
        }
    } else {
        column_spacing / 2.0
    };
    let end = if data_column_index == column_count - 1 {
        horizontal_margin
    } else {
        column_spacing / 2.0
    };
    horizontal_insets(start, end, direction)
}

/// The row divider's border side, reusing [`crate::divider`]'s own
/// established M3 default color, `ColorScheme.outlineVariant`.
fn row_border_side(color_scheme: &ColorScheme, thickness: f64) -> BorderSide {
    BorderSide::new(color_scheme.outline_variant, thickness, BorderStyle::Solid)
}

/// A [`TableRow`]'s background/border decoration: a bottom border when
/// [`DataTable::show_bottom_border`] is set, else a top border for every row
/// EXCEPT `row_index == 0` (the heading row never gets a top border), else no
/// border at all.
fn row_decoration(
    row_index: usize,
    show_bottom_border: bool,
    color: Option<Color>,
    border_side: BorderSide,
) -> BoxDecoration {
    let border = if show_bottom_border {
        Some(Border::new(None, None, Some(border_side), None))
    } else if row_index == 0 {
        None
    } else {
        Some(Border::new(Some(border_side), None, None, None))
    };
    BoxDecoration::new().set_color(color).set_border(border)
}

/// Whether every selectable row is selected (`all_checked`) and whether some
/// but not all are (`some_checked`, driving the heading checkbox's
/// indeterminate tristate).
fn selection_summary(rows: &[DataRow], display_checkbox_column: bool) -> (bool, bool) {
    if !display_checkbox_column {
        return (false, false);
    }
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

// =============================================================================
// Cell construction
// =============================================================================

/// Wraps `content` in an [`InkWell`] bound to `on_tap`, applying `overlay`
/// only when the widget/theme cascade set one — an unset cascade leaves
/// `InkWell`'s own "paints nothing extra" default in place rather than
/// forcing a color. See [`ResolvedDataTableStyle::data_row_color`]'s doc
/// comment.
#[track_caller]
fn wrap_selectable(
    content: BoxedView,
    on_tap: impl Fn(&mut flui_sdk::view::EventContext<'_>) + 'static,
    overlay: Option<RowColorProperty>,
) -> BoxedView {
    let mut ink_well = InkWell::new().child(content).on_tap(on_tap);
    if let Some(overlay) = overlay {
        ink_well = ink_well.overlay_color(overlay);
    }
    ink_well.boxed()
}

/// The heading checkbox cell: a tristate [`Checkbox`] named `label`, centered in its
/// margin, wrapped to fill the checkbox column's cell.
#[track_caller]
fn header_checkbox_cell(
    checked: Option<bool>,
    on_change: impl Fn(&mut flui_sdk::view::EventContext<'_>, Option<bool>) + 'static,
    margin_start: f64,
    margin_end: f64,
    direction: TextDirection,
    label: String,
) -> BoxedView {
    let checkbox = Checkbox::tristate(checked).on_changed(on_change);
    let content = Semantics::new().container(true).child(
        Padding::new(horizontal_insets(margin_start, margin_end, direction))
            .child(Center::new().child(Semantics::new().label(label).child(checkbox))),
    );
    TableCell::new(TableCellVerticalAlignment::Fill, content).boxed()
}

/// A data row's checkbox cell: a non-tristate [`Checkbox`] named `label`, with the whole
/// cell also tap-toggling the row when selectable.
fn row_checkbox_cell(
    selected: bool,
    on_select_changed: Option<RowSelectCallback>,
    margin_start: f64,
    margin_end: f64,
    direction: TextDirection,
    label: String,
    overlay: Option<RowColorProperty>,
) -> BoxedView {
    let mut checkbox = Checkbox::new(selected);
    if let Some(handler) = on_select_changed.clone() {
        checkbox = checkbox.on_changed(move |ctx, next| handler(ctx, next.unwrap_or(false)));
    }
    let content: BoxedView = Semantics::new()
        .container(true)
        .child(
            Padding::new(horizontal_insets(margin_start, margin_end, direction))
                .child(Center::new().child(Semantics::new().label(label).child(checkbox))),
        )
        .boxed();

    let wrapped = match on_select_changed {
        Some(handler) => wrap_selectable(content, move |ctx| handler(ctx, !selected), overlay),
        None => content,
    };
    TableCell::new(TableCellVerticalAlignment::Fill, wrapped).boxed()
}

/// A heading cell: the column's label, end-aligned when [`DataColumn::numeric`]
/// and start-aligned otherwise, at the resolved heading text style and row
/// height (sorting arrow omitted — see [`DataTable`]'s docs).
fn header_cell(
    label: BoxedView,
    numeric: bool,
    padding: EdgeInsets,
    direction: TextDirection,
    text_style: TextStyle,
    height: f64,
) -> BoxedView {
    let alignment = cell_alignment(numeric, direction);
    Semantics::new()
        .role(SemanticsRole::ColumnHeader)
        .child(
            Container::new()
                .padding(padding)
                .height(height)
                .alignment(alignment)
                .child(DefaultTextStyle::new(text_style, label)),
        )
        .boxed()
}

/// A data cell: the cell's child, end-aligned when [`DataColumn::numeric`] and
/// start-aligned otherwise, at the resolved data text style and row height
/// range, wrapped in an [`InkWell`] when the cell or its row is tappable
/// (edit-icon/placeholder omitted — see [`DataTable`]'s docs).
#[expect(
    clippy::too_many_arguments,
    reason = "the per-cell parameters are independent resolved values; a patch struct would only relocate the list"
)]
fn data_cell(
    cell: &DataCell,
    numeric: bool,
    padding: EdgeInsets,
    direction: TextDirection,
    text_style: TextStyle,
    min_height: f64,
    max_height: f64,
    row_toggle: Option<CellTapCallback>,
    overlay: Option<RowColorProperty>,
) -> BoxedView {
    let alignment = cell_alignment(numeric, direction);
    let constraints = BoxConstraints::new(0.0, f64::INFINITY, min_height, max_height);
    let content: BoxedView = Container::new()
        .padding(padding)
        .constraints(constraints)
        .alignment(alignment)
        .child(DefaultTextStyle::new(text_style, cell.child.clone()))
        .boxed();

    if let Some(on_tap) = cell.on_tap.clone() {
        wrap_selectable(content, move |ctx| on_tap(ctx), overlay)
    } else if let Some(toggle) = row_toggle {
        wrap_selectable(content, move |ctx| toggle(ctx), overlay)
    } else {
        content
    }
}

/// Makes every row exactly `columns` cells long, padding with empty cells and
/// dropping extras, and warns once per construction when it changes anything.
fn square_up_rows(mut rows: Vec<DataRow>, columns: usize) -> Vec<DataRow> {
    if rows.iter().all(|row| row.cells.len() == columns) {
        return rows;
    }

    let found: Vec<usize> = rows.iter().map(|row| row.cells.len()).collect();
    tracing::warn!(
        expected = columns,
        ?found,
        "DataTable: the rows do not all have one cell per column; short rows \
         are padded with empty cells and extra cells are dropped. Give every \
         row one cell per column."
    );

    for row in &mut rows {
        row.cells.truncate(columns);
        while row.cells.len() < columns {
            row.cells.push(DataCell::new(SizedBox::shrink()));
        }
    }
    rows
}

impl StatelessView for DataTable {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // No shape check: `DataTable::new` squared the rows up, so the
        // `row.cells[col_index]` below cannot be out of range.
        let theme = Theme::of(ctx);
        let style = resolve_style(self, &theme);
        // Read in build: the cells resolve their start and end edges against it
        // before `Container` and `Padding`, which take physical geometry.
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);

        let any_row_selectable = self.rows.iter().any(|row| row.on_select_changed.is_some());
        let display_checkbox_column = self.show_checkbox_column && any_row_selectable;
        let (all_checked, some_checked) = selection_summary(&self.rows, display_checkbox_column);
        let only_text = only_text_column(&self.columns);
        let column_count = self.columns.len() + usize::from(display_checkbox_column);
        let border_side = row_border_side(&theme.color_scheme, style.divider_thickness);

        let mut column_widths: Vec<(usize, TrackSize)> = Vec::with_capacity(column_count);
        if display_checkbox_column {
            column_widths.push((
                0,
                TrackSize::Fixed(checkbox_column_width(
                    style.checkbox_margin_start,
                    style.checkbox_margin_end,
                )),
            ));
        }
        for (index, column) in self.columns.iter().enumerate() {
            let display_index = index + usize::from(display_checkbox_column);
            column_widths.push((display_index, column_table_width(column, index, only_text)));
        }

        // ---- heading row ----
        let mut heading_cells: Vec<BoxedView> = Vec::with_capacity(column_count);
        if display_checkbox_column {
            let checked = if some_checked {
                None
            } else {
                Some(all_checked)
            };
            let rows_snapshot: Vec<(bool, RowSelectCallback)> = if self.on_select_all.is_some() {
                Vec::new()
            } else {
                self.rows
                    .iter()
                    .filter_map(|row| {
                        row.on_select_changed
                            .as_ref()
                            .map(|handler| (row.selected, handler.clone()))
                    })
                    .collect()
            };
            let on_select_all = self.on_select_all.clone();
            heading_cells.push(header_checkbox_cell(
                checked,
                move |ctx, next: Option<bool>| {
                    let effective = some_checked || next.unwrap_or(false);
                    if let Some(handler) = &on_select_all {
                        handler(ctx, effective);
                    } else {
                        for (selected, handler) in &rows_snapshot {
                            if *selected != effective {
                                handler(ctx, effective);
                            }
                        }
                    }
                },
                style.checkbox_margin_start,
                style.checkbox_margin_end,
                direction,
                localized(ctx, WidgetsLocalizations::select_all_button_label).to_owned(),
            ));
        }
        for (index, column) in self.columns.iter().enumerate() {
            let padding = cell_padding(
                index,
                self.columns.len(),
                display_checkbox_column,
                style.checkbox_margin_is_set,
                style.horizontal_margin,
                style.column_spacing,
                direction,
            );
            heading_cells.push(header_cell(
                column.label.clone(),
                column.numeric,
                padding,
                direction,
                style.heading_text_style.clone(),
                style.heading_row_height,
            ));
        }
        let heading_decoration = row_decoration(
            0,
            self.show_bottom_border,
            style.heading_row_color,
            border_side,
        );
        let mut table_rows = Vec::with_capacity(self.rows.len() + 1);
        table_rows.push(TableRow::new(heading_cells).decoration(heading_decoration));
        let row_localizations = display_checkbox_column
            .then(|| flui_sdk::widgets::BoxedWidgetsLocalizations::maybe_of(ctx));

        // ---- data rows ----
        for (row_index, row) in self.rows.iter().enumerate() {
            let is_disabled = any_row_selectable && row.on_select_changed.is_none();
            let states = row_states(row.selected, is_disabled);
            let row_color = resolve_row_color(
                style.data_row_color.as_ref(),
                &style.default_row_color,
                states,
            );
            let overlay = style.data_row_color.clone();

            let mut cells: Vec<BoxedView> = Vec::with_capacity(column_count);
            if display_checkbox_column {
                let row_label = match row_localizations.as_ref().and_then(Option::as_ref) {
                    Some(strings) => strings.select_row_label(row_index + 1),
                    None => flui_sdk::widgets::DefaultWidgetsLocalizations
                        .select_row_label(row_index + 1),
                };
                cells.push(row_checkbox_cell(
                    row.selected,
                    row.on_select_changed.clone(),
                    style.checkbox_margin_start,
                    style.checkbox_margin_end,
                    direction,
                    row_label,
                    overlay.clone(),
                ));
            }
            let row_toggle: Option<CellTapCallback> =
                row.on_select_changed.clone().map(|handler| {
                    let selected = row.selected;
                    Rc::new(move |ctx: &mut flui_sdk::view::EventContext<'_>| {
                        handler(ctx, !selected);
                    }) as CellTapCallback
                });
            for (col_index, column) in self.columns.iter().enumerate() {
                let padding = cell_padding(
                    col_index,
                    self.columns.len(),
                    display_checkbox_column,
                    style.checkbox_margin_is_set,
                    style.horizontal_margin,
                    style.column_spacing,
                    direction,
                );
                cells.push(data_cell(
                    &row.cells[col_index],
                    column.numeric,
                    padding,
                    direction,
                    style.data_text_style.clone(),
                    style.data_row_min_height,
                    style.data_row_max_height,
                    row_toggle.clone(),
                    overlay.clone(),
                ));
            }

            let decoration = row_decoration(
                row_index + 1,
                self.show_bottom_border,
                row_color,
                border_side,
            );
            table_rows.push(TableRow::new(cells).decoration(decoration));
        }

        let table = Table::new(table_rows)
            .column_widths(column_widths)
            .default_vertical_alignment(TableCellVerticalAlignment::Middle);

        let material = Material::new().color(Color::TRANSPARENT).child(table);
        let mut container = Container::new();
        if let Some(decoration) = style.decoration {
            container = container.decoration(decoration);
        }
        container.child(material)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_style_sanitizes_negative_and_non_finite_metrics() {
        let theme = ThemeData::light();
        for bad in [-8.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let table = DataTable::new(
                vec![DataColumn::new(flui_sdk::widgets::Text::new("Col"))],
                vec![],
            )
            .horizontal_margin(bad)
            .checkbox_horizontal_margin(bad)
            .column_spacing(bad)
            .divider_thickness(bad);
            let style = resolve_style(&table, &theme);
            assert_eq!(style.horizontal_margin, DEFAULT_HORIZONTAL_MARGIN);
            assert_eq!(style.checkbox_margin_start, DEFAULT_HORIZONTAL_MARGIN);
            assert_eq!(style.checkbox_margin_end, DEFAULT_HORIZONTAL_MARGIN / 2.0);
            assert_eq!(style.column_spacing, DEFAULT_COLUMN_SPACING);
            assert_eq!(style.divider_thickness, DEFAULT_DIVIDER_THICKNESS);
        }
    }
}
