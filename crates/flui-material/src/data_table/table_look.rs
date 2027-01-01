//! What the rows of a data table look like, whether they are all built ([`DataTable`](crate::DataTable)) or only
//! those near the window ([`SliverDataTable`](crate::SliverDataTable)).

use std::rc::Rc;

use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::{
    Border, BorderSide, BorderStyle, BoxDecoration, Color, DecorationGeometry,
};
use flui_sdk::painting::typography::{TextOverflow, TextStyle};
use flui_sdk::painting::{Alignment, AlignmentDirectional};
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::TableCellVerticalAlignment;
use flui_sdk::rendering::objects::TrackSize;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, Container, DefaultTextLimits, DefaultTextStyle, Directionality, MergeSemantics,
    Messages, Padding, Semantics, TableCell, TableRow, WidgetState, WidgetStateProperty,
    WidgetStates, WidgetsMessages,
};

use super::{CellTapCallback, DataCell, DataColumn, DataRow, RowColorProperty, RowSelectCallback};
use crate::checkbox::{CHECKBOX_EDGE_SIZE, Checkbox};
use crate::color_scheme::ColorScheme;
use crate::horizontal_side::horizontal_insets;
use crate::ink_well::InkWell;
use crate::theme::Theme;
use crate::theme_data::{DataTableThemeData, ThemeData};

/// The default heading row height.
const DEFAULT_HEADING_ROW_HEIGHT: f64 = 56.0;
/// The default horizontal margin.
const DEFAULT_HORIZONTAL_MARGIN: f64 = 24.0;
/// The default column spacing.
const DEFAULT_COLUMN_SPACING: f64 = 56.0;
/// The default divider thickness.
const DEFAULT_DIVIDER_THICKNESS: f64 = 1.0;
/// The minimum interactive dimension (`48.0`), which a data row is tall by default. Not `52.0`.
pub(super) const DEFAULT_DATA_ROW_HEIGHT: f64 = 48.0;
/// The selected-row default color's opacity: `colorScheme.primary` at `0.08`.
const SELECTED_ROW_OPACITY: f64 = 0.08;

/// What a table says of all its rows at once.
pub(super) struct TableOptions<'a> {
    pub(super) columns: &'a Rc<[DataColumn]>,
    /// The table's own values, over the theme's.
    pub(super) style: &'a DataTableThemeData,
    pub(super) show_bottom_border: bool,
    /// Whether a column of checkboxes leads the others.
    pub(super) has_checkboxes: bool,
    /// Whether a row can be selected: one that cannot is then disabled, with a checkbox or without.
    pub(super) is_selectable: bool,
    /// Whether a `SliverTable` lays the rows out. It announces the headings itself, and its columns
    /// are not measured for every row, so a text that is too wide for its column ends in an ellipsis.
    pub(super) is_lazy: bool,
}

/// The columns, the resolved style and the ambient values that every row of a table is built by.
pub(super) struct TableLook {
    columns: Rc<[DataColumn]>,
    pub(super) style: ResolvedDataTableStyle,
    has_checkboxes: bool,
    show_bottom_border: bool,
    is_selectable: bool,
    is_lazy: bool,
    divider: BorderSide,
    /// The cells resolve their start and end edges against it before `Container` and `Padding`,
    /// which take physical geometry.
    direction: TextDirection,
    /// What names the row checkboxes, read in the table's build.
    messages: Option<Messages>,
}

impl TableLook {
    pub(super) fn read(options: &TableOptions<'_>, ctx: &dyn BuildContext) -> Self {
        let theme = Theme::of(ctx);
        let mut style = resolve_style(options.style, &theme, options.is_lazy);
        if options.is_lazy && style.data_row_max_height == 0.0 {
            // An extent of a lazy row is above zero.
            style.data_row_min_height = DEFAULT_DATA_ROW_HEIGHT;
            style.data_row_max_height = DEFAULT_DATA_ROW_HEIGHT;
        }
        Self {
            columns: Rc::clone(options.columns),
            has_checkboxes: options.has_checkboxes,
            show_bottom_border: options.show_bottom_border,
            is_selectable: options.is_selectable,
            is_lazy: options.is_lazy,
            divider: row_border_side(&theme.color_scheme, style.divider_thickness),
            style,
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            messages: options.has_checkboxes.then(|| Messages::of(ctx)),
        }
    }

    /// `rows` with what a data cell does with a text it has no room for: one line where a row has one
    /// height, the lines it has room for elsewhere, and an ellipsis for the rest.
    pub(super) fn limited(&self, rows: impl IntoView) -> DefaultTextLimits {
        let is_one_line = self.style.data_row_min_height == self.style.data_row_max_height;
        DefaultTextLimits::new(u32::from(is_one_line), TextOverflow::Ellipsis, rows)
    }

    /// The width of each column, the one of the checkboxes included.
    pub(super) fn tracks(&self) -> Vec<TrackSize> {
        let only_text = only_text_column(&self.columns);
        let checkboxes = self.has_checkboxes.then(|| {
            let (start, end) = self.checkbox_margins();
            TrackSize::Fixed(checkbox_column_width(start, end))
        });
        let columns = self.columns.iter().enumerate();
        checkboxes
            .into_iter()
            .chain(columns.map(|(index, column)| column_table_width(column, index, only_text)))
            .collect()
    }

    /// The heading row on `color`. `select_all` is what its checkbox shows and does, when it has one.
    pub(super) fn heading(
        &self,
        select_all: Option<SelectAll>,
        color: Option<Color>,
        ctx: &dyn BuildContext,
    ) -> TableRow {
        let checkbox = self.has_checkboxes.then(|| match select_all {
            Some(SelectAll { checked, on_change }) => {
                let (start, end) = self.checkbox_margins();
                let label = WidgetsMessages::SELECT_ALL.resolve(ctx);
                header_checkbox_cell(checked, on_change, start, end, self.direction, label.into())
            }
            None => flui_sdk::widgets::SizedBox::shrink().boxed(),
        });
        let labels = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| self.heading_cell(column, self.padding(index)));
        let decoration = row_decoration(0, self.show_bottom_border, color, self.divider);
        TableRow::new(checkbox.into_iter().chain(labels).collect()).decoration(decoration)
    }

    /// The row of the data at `index`, which has a cell for each column.
    pub(super) fn row(&self, index: usize, row: &DataRow) -> TableRow {
        let is_disabled = self.is_selectable && row.on_select_changed.is_none();
        let color = resolve_row_color(
            self.style.data_row_color.as_ref(),
            &self.style.default_row_color,
            row_states(row.selected, is_disabled),
        );
        let checkbox = self.has_checkboxes.then(|| {
            let label = String::from(
                self.messages
                    .as_ref()
                    .expect("BUG: a table with checkboxes read its messages in its build")
                    .text(WidgetsMessages::select_row(index + 1)),
            );
            let (start, end) = self.checkbox_margins();
            row_checkbox_cell(
                row.selected,
                row.on_select_changed.clone(),
                start,
                end,
                self.direction,
                label,
                self.style.data_row_color.clone(),
            )
        });
        let toggle: Option<CellTapCallback> = row.on_select_changed.clone().map(|handler| {
            let selected = row.selected;
            Rc::new(move |ctx: &mut EventContext<'_>| handler(ctx, !selected)) as CellTapCallback
        });
        let columns = self.columns.iter().zip(&row.cells).enumerate();
        let cells = columns.map(|(at, (column, cell))| {
            self.data_cell(cell, column.numeric, self.padding(at), toggle.clone())
        });
        let cells = checkbox.into_iter().chain(cells).collect();
        let decoration = row_decoration(index + 1, self.show_bottom_border, color, self.divider);
        let built = TableRow::new(cells).decoration(decoration);
        match &row.key {
            Some(keyed) => keyed(built),
            None => built,
        }
    }

    fn checkbox_margins(&self) -> (f64, f64) {
        (
            self.style.checkbox_margin_start,
            self.style.checkbox_margin_end,
        )
    }

    fn padding(&self, column: usize) -> EdgeInsets {
        cell_padding(
            column,
            self.columns.len(),
            self.has_checkboxes,
            self.style.checkbox_margin_is_set,
            self.style.horizontal_margin,
            self.style.column_spacing,
            self.direction,
        )
    }

    /// A heading cell: the column's label, end-aligned when [`DataColumn::numeric`] and
    /// start-aligned otherwise, at the resolved heading text style and row height (sorting arrow
    /// omitted: see [`DataTable`](crate::DataTable)'s docs).
    fn heading_cell(&self, column: &DataColumn, padding: EdgeInsets) -> BoxedView {
        let style = &self.style;
        let text: BoxedView =
            DefaultTextStyle::new(style.heading_text_style.clone(), column.label.clone()).boxed();
        let text = if self.is_lazy {
            DefaultTextLimits::new(0, TextOverflow::Ellipsis, text).boxed()
        } else {
            text
        };
        let heights = BoxConstraints::new(
            0.0,
            f64::INFINITY,
            style.heading_row_height,
            style.heading_row_max_height,
        );
        let cell = Container::new()
            .padding(padding)
            .constraints(heights)
            .alignment(cell_alignment(column.numeric, self.direction))
            .child(text);
        if self.is_lazy {
            return cell.boxed();
        }
        Semantics::new()
            .role(SemanticsRole::ColumnHeader)
            .child(cell)
            .boxed()
    }

    /// A data cell: the cell's child, end-aligned when [`DataColumn::numeric`] and start-aligned
    /// otherwise, at the resolved data text style and row height range, wrapped in an [`InkWell`]
    /// when the cell or its row is tappable (edit icon and placeholder omitted, see [`DataTable`](crate::DataTable)).
    fn data_cell(
        &self,
        cell: &DataCell,
        numeric: bool,
        padding: EdgeInsets,
        row_toggle: Option<CellTapCallback>,
    ) -> BoxedView {
        let style = &self.style;
        let heights = BoxConstraints::new(
            0.0,
            f64::INFINITY,
            style.data_row_min_height,
            style.data_row_max_height,
        );
        let text = DefaultTextStyle::new(style.data_text_style.clone(), cell.child.clone()).boxed();
        let content = Container::new()
            .padding(padding)
            .constraints(heights)
            .alignment(cell_alignment(numeric, self.direction))
            .child(text)
            .boxed();
        match cell.on_tap.clone().or(row_toggle) {
            Some(on_tap) => {
                let overlay = style.data_row_color.clone();
                wrap_selectable(content, move |ctx| on_tap(ctx), overlay)
            }
            None => content,
        }
    }
}

/// Runs with what the heading's checkbox would show next.
type HeadingCallback = Rc<dyn Fn(&mut EventContext<'_>, Option<bool>)>;

/// The checkbox of the heading: what it shows, and what a tap on it does.
pub(super) struct SelectAll {
    /// `None` when some rows are selected and others are not.
    pub(super) checked: Option<bool>,
    pub(super) on_change: HeadingCallback,
}

// =============================================================================
// Style resolution: widget -> theme -> M3 default, pure and unit-testable
// (mirrors `crate::divider::resolve_style`).
// =============================================================================

/// [`DataTable`](crate::DataTable)'s theme-resolved geometry/color/text-style: see
/// [`resolve_style`]'s doc comment for the cascade.
pub(super) struct ResolvedDataTableStyle {
    pub(super) decoration: Option<DecorationGeometry>,
    /// The widget/theme `dataRowColor` override cascade: `None` when
    /// neither tier set one (distinct from "resolves to no color for these
    /// states", which is `Some` wrapping a property that itself returns
    /// `None`). Used BOTH for each row's background (with the M3 selected-row
    /// default layered under it) and for the row `InkWell`'s overlay color
    /// (WITHOUT that default: see [`DataTable`](crate::DataTable)'s docs' overlay note).
    pub(super) data_row_color: Option<RowColorProperty>,
    /// The M3 default row-color resolver: `Selected` -> `primary@8%`, else
    /// no color. Always present (unlike `data_row_color`).
    pub(super) default_row_color: RowColorProperty,
    pub(super) data_row_min_height: f64,
    pub(super) data_row_max_height: f64,
    pub(super) data_text_style: TextStyle,
    /// The heading row's resolved background color: pre-resolved against
    /// the empty state set (a heading row has no per-state variation).
    pub(super) heading_row_color: Option<Color>,
    pub(super) heading_row_height: f64,
    /// As high as the heading where the application gave its height, and unbounded where it did not
    /// and every row is built.
    pub(super) heading_row_max_height: f64,
    pub(super) heading_text_style: TextStyle,
    pub(super) horizontal_margin: f64,
    pub(super) column_spacing: f64,
    pub(super) divider_thickness: f64,
    pub(super) checkbox_margin_start: f64,
    pub(super) checkbox_margin_end: f64,
    pub(super) checkbox_margin_is_set: bool,
}

/// Resolves the M3 `DataTable` defaults through the widget -> theme ->
/// default cascade, per field: the widget's own value wins over the theme's,
/// which wins over the constant default.
///
/// A height nobody gave is a least one where every row is built, and the row grows with its text.
/// Every row of a lazy table has the one height it is given, so there it is a height.
fn resolve_style(
    widget: &DataTableThemeData,
    theme: &ThemeData,
    is_lazy: bool,
) -> ResolvedDataTableStyle {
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
    let grown = |least: f64| if is_lazy { least } else { f64::INFINITY };
    let given_heading_height = widget
        .heading_row_height
        .or_else(|| table_theme.and_then(|t| t.heading_row_height))
        .filter(|height| height.is_finite() && *height >= 0.0);
    let heading_row_height = given_heading_height.unwrap_or(DEFAULT_HEADING_ROW_HEIGHT);
    let heading_row_max_height =
        given_heading_height.unwrap_or_else(|| grown(DEFAULT_HEADING_ROW_HEIGHT));
    let raw_min_height = widget
        .data_row_min_height
        .or_else(|| table_theme.and_then(|t| t.data_row_min_height))
        .unwrap_or(DEFAULT_DATA_ROW_HEIGHT);
    let data_row_min_height = if raw_min_height.is_finite() && raw_min_height >= 0.0 {
        raw_min_height
    } else {
        DEFAULT_DATA_ROW_HEIGHT
    };
    let data_row_max_height = widget
        .data_row_max_height
        .or_else(|| table_theme.and_then(|t| t.data_row_max_height))
        .filter(|height| !height.is_nan() && *height >= 0.0)
        .unwrap_or_else(|| grown(DEFAULT_DATA_ROW_HEIGHT))
        .max(data_row_min_height);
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
        heading_row_max_height,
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
/// `default_row_color`: this is the value `build` passes as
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
// Column-width / layout resolution: pure and unit-testable.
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
/// default heuristic: `Intrinsic { flex: Some(1.0) }` for the sole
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
/// [`DataTable::show_bottom_border`](crate::DataTable::show_bottom_border) is set, else a top border for every row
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

// =============================================================================
// Cell construction
// =============================================================================

/// Wraps `content` in an [`InkWell`] bound to `on_tap`, applying `overlay`
/// only when the widget/theme cascade set one: an unset cascade leaves
/// `InkWell`'s own "paints nothing extra" default in place rather than
/// forcing a color. See [`ResolvedDataTableStyle::data_row_color`]'s doc
/// comment.
#[track_caller]
fn wrap_selectable(
    content: BoxedView,
    on_tap: impl Fn(&mut EventContext<'_>) + 'static,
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
    on_change: HeadingCallback,
    margin_start: f64,
    margin_end: f64,
    direction: TextDirection,
    label: String,
) -> BoxedView {
    let checkbox = Checkbox::tristate(checked).on_changed(move |ctx, next| on_change(ctx, next));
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
    _overlay: Option<RowColorProperty>,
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
        // Merged, or a cell that is a node of its own takes the padding's tap for an action.
        // Use GestureDetector rather than a second focusable InkWell so the inner Checkbox
        // remains the single keyboard Tab stop for this cell.
        Some(handler) => MergeSemantics::new()
            .child(
                flui_sdk::widgets::GestureDetector::new()
                    .on_tap(move |ctx| handler(ctx, !selected))
                    .child(content),
            )
            .boxed(),
        None => content,
    };
    TableCell::new(TableCellVerticalAlignment::Fill, wrapped).boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_style_sanitizes_negative_and_non_finite_metrics() {
        let theme = ThemeData::light();
        for bad in [-8.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let given = DataTableThemeData {
                horizontal_margin: Some(bad),
                checkbox_horizontal_margin: Some(bad),
                column_spacing: Some(bad),
                divider_thickness: Some(bad),
                heading_row_height: Some(bad),
                data_row_min_height: Some(bad),
                data_row_max_height: Some(bad),
                ..DataTableThemeData::default()
            };
            let style = resolve_style(&given, &theme, true);
            assert_eq!(style.horizontal_margin, DEFAULT_HORIZONTAL_MARGIN);
            assert_eq!(style.checkbox_margin_start, DEFAULT_HORIZONTAL_MARGIN);
            assert_eq!(style.checkbox_margin_end, DEFAULT_HORIZONTAL_MARGIN / 2.0);
            assert_eq!(style.column_spacing, DEFAULT_COLUMN_SPACING);
            assert_eq!(style.divider_thickness, DEFAULT_DIVIDER_THICKNESS);
            assert_eq!(style.heading_row_height, DEFAULT_HEADING_ROW_HEIGHT);
            assert_eq!(style.data_row_min_height, DEFAULT_DATA_ROW_HEIGHT);
            // A row may be as tall as its content.
            let most = if bad == f64::INFINITY {
                bad
            } else {
                DEFAULT_DATA_ROW_HEIGHT
            };
            assert_eq!(style.data_row_max_height, most);
        }
    }

    #[test]
    fn resolve_style_keeps_a_metric_of_zero() {
        let given = DataTableThemeData {
            horizontal_margin: Some(0.0),
            checkbox_horizontal_margin: Some(0.0),
            column_spacing: Some(0.0),
            divider_thickness: Some(0.0),
            heading_row_height: Some(0.0),
            data_row_min_height: Some(0.0),
            data_row_max_height: Some(0.0),
            ..DataTableThemeData::default()
        };
        let style = resolve_style(&given, &ThemeData::light(), true);
        let metrics = [
            style.horizontal_margin,
            style.checkbox_margin_start,
            style.checkbox_margin_end,
            style.column_spacing,
            style.divider_thickness,
            style.heading_row_height,
            style.data_row_min_height,
            style.data_row_max_height,
        ];
        assert_eq!(metrics, [0.0; 8]);
    }
}
