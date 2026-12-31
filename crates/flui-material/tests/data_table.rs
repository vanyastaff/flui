//! `DataTable` mounted in a window: geometry, selection dispatch and the theme cascade reach a
//! mounted tree, not just `data_table.rs`'s own pure-function unit tests (`resolve_style`,
//! `selection_summary`, `row_decoration`) computed in isolation.
//!
//! A cell is read where the window shows it: a heading cell is its column header's node, a text
//! cell its label's node (the cell's container holds the text), and a checkbox cell the padding
//! around its centred checkbox (`RenderPadding`, the only padding a data table builds), the
//! checkbox itself the `RenderAlign` in it. A label's glyphs are the paragraph under its node.
//!
//! Flutter 3.50.1's `DataTable` gives its checkboxes no label (`_buildCheckbox`). FLUI's names
//! them from the ambient localizations, and a test with checkboxes reads each name before its
//! end, whose audit finds no unnamed control.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_material::{
    DataCell, DataColumn, DataRow, DataTable, DataTableThemeData, Theme, ThemeData,
};
use flui_objects::{RenderAlign, RenderPadding, RenderParagraph, RenderTable};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::{Checked, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::{Rect, Size};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BoxDecoration, Color};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::objects::TrackSize;
use flui_sdk::widgets::{Text, WidgetState, WidgetStateProperty, WidgetStates};
use flui_testing::fixture::Constrain;
use flui_testing::log_capture::capture;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

use crate::common;

fn text_column(label: &str) -> DataColumn {
    DataColumn::new(Text::new(label.to_string()))
}

fn text_cell(label: &str) -> DataCell {
    DataCell::new(Text::new(label.to_string()))
}

/// `table` under `theme`, laid out under loose 400 by 400 constraints.
fn mount(theme: ThemeData, table: impl flui_sdk::view::IntoView) -> Tester {
    Tester::mount_in(
        Constrain::loose(Size::new(400.0, 400.0)).child(Theme::new(theme, table)),
        TestWindow::new(WindowSpec::new(400, 400)),
    )
}

/// The window rect of the cell whose label or heading is `text`.
fn cell(t: &mut Tester, text: &str) -> Rect {
    let rect = t.rect(&find::text(text));
    Rect::from_ltwh(rect.x, rect.y, rect.width, rect.height)
}

/// The window rect of the glyphs of the label `text`.
fn label(t: &mut Tester, text: &str) -> Rect {
    t.frame()
        .geometry::<RenderParagraph>(&find::text(text))
        .expect("one paragraph lays out the label")
        .rect()
        .expect("the label is laid out")
}

/// The checkbox cells, one a row from the heading down.
fn checkbox_cells(t: &mut Tester) -> Vec<Rect> {
    let mut cells: Vec<Rect> = t
        .frame()
        .render_all::<Mounted<RenderPadding>>()
        .iter()
        .map(|cell| cell.rect().expect("the cell is laid out"))
        .collect();
    cells.sort_by(|a, b| a.top().total_cmp(&b.top()));
    cells
}

/// Ends `t` after reading that its table names each checkbox as the ambient localizations
/// do: the heading's "Select all", each data row's "Select row N" from the first row down.
/// The end's audit then finds no unnamed control.
fn finish_with_its_checkboxes_named(mut t: Tester) {
    let names: Vec<Option<String>> = t
        .find_all(&find::role(Role::CheckBox).all())
        .into_iter()
        .map(|found| found.node.name)
        .collect();
    let expected: Vec<Option<String>> = std::iter::once("Select all".to_owned())
        .chain((1..names.len()).map(|row| format!("Select row {row}")))
        .map(Some)
        .collect();
    assert!(!names.is_empty(), "the table has checkboxes");
    assert_eq!(names, expected, "each checkbox is named");
    t.finish();
}
// =============================================================================
// Mount + geometry
// =============================================================================

/// A widget-level override beats the theme tier, which beats the M3 default
/// — the full triple, proven on a mounted tree (the theme-vs-default and
/// widget-vs-theme halves are already unit-tested in isolation against
/// `resolve_style`; this closes the loop end to end).
pub fn widget_override_beats_theme_beats_default_on_a_mounted_tree() {
    let mut theme = ThemeData::light();
    theme.data_table_theme = Some(DataTableThemeData {
        heading_row_height: Some(80.0),
        ..Default::default()
    });
    let table = DataTable::new(
        vec![text_column("Name")],
        vec![DataRow::new(vec![text_cell("Ada")])],
    )
    .heading_row_height(96.0);
    let mut t = mount(theme, table);

    assert_eq!(
        cell(&mut t, "Name").height(),
        96.0,
        "the widget-level override must win over both the theme and the M3 default"
    );
    t.finish();
}

fn table_cell_insets(theme_margin: Option<f64>, widget_margin: Option<f64>) -> [f64; 3] {
    let mut theme = ThemeData::light();
    theme.data_table_theme = Some(DataTableThemeData {
        checkbox_horizontal_margin: theme_margin,
        ..Default::default()
    });
    let mut table = DataTable::new(
        vec![text_column("Heading").column_width(TrackSize::Fixed(140.0))],
        vec![DataRow::new(vec![text_cell("Entry")]).on_select_changed(|_, _| {})],
    );
    if let Some(margin) = widget_margin {
        table = table.checkbox_horizontal_margin(margin);
    }
    let mut t = mount(theme, table);
    let insets = [
        label(&mut t, "Heading").left() - cell(&mut t, "Heading").left(),
        label(&mut t, "Entry").left() - cell(&mut t, "Entry").left(),
        checkbox_cells(&mut t)[0].width(),
    ];
    finish_with_its_checkboxes_named(t);
    insets
}

pub fn themed_checkbox_margin_matches_the_same_widget_margin() {
    let themed = table_cell_insets(Some(13.0), None);
    let overridden = table_cell_insets(None, Some(13.0));
    assert_eq!(
        themed, overridden,
        "both cascade tiers must lay out the same cells"
    );
    assert_eq!(themed, [24.0, 24.0, 44.0]);
}

pub fn checkbox_margin_override_beats_the_theme_without_changing_default_spacing() {
    assert_eq!(table_cell_insets(Some(13.0), Some(7.0)), [24.0, 24.0, 32.0]);
    assert_eq!(table_cell_insets(None, None), [12.0, 12.0, 54.0]);
}

/// The checkbox column leads from the reading start edge; in each row the
/// checkbox sits its start margin in from that edge, a text label its start
/// padding, and a numeric label its end padding in from the other edge. In RTL
/// every inset lands on the mirrored side.
pub fn a_data_table_lays_out_from_the_reading_start_edge() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::Directionality;

    // Per direction: whether the checkbox column is left of the text column,
    // and for the heading row then the data row, the checkbox's inset from
    // its cell's start edge, the text label's inset from its cell's start
    // edge and the numeric label's inset from its cell's end edge.
    let measure = |direction: TextDirection| {
        let table = DataTable::new(
            vec![
                text_column("Name").column_width(TrackSize::Fixed(140.0)),
                text_column("Age")
                    .numeric(true)
                    .column_width(TrackSize::Fixed(120.0)),
            ],
            vec![
                DataRow::new(vec![text_cell("Ada"), text_cell("36")]).on_select_changed(|_, _| {}),
            ],
        );
        let mut t = mount(ThemeData::light(), Directionality::new(direction, table));
        let start_inset = |outer: Rect, inner: Rect| match direction {
            TextDirection::Ltr => inner.left() - outer.left(),
            TextDirection::Rtl => outer.right() - inner.right(),
        };
        let end_inset = |outer: Rect, inner: Rect| match direction {
            TextDirection::Ltr => outer.right() - inner.right(),
            TextDirection::Rtl => inner.left() - outer.left(),
        };

        let checkbox_cells = checkbox_cells(&mut t);
        // Each checkbox is centered in its cell's content box, the only `Center`s
        // a data table builds.
        let mut centred: Vec<Rect> = t
            .frame()
            .render_all::<Mounted<RenderAlign>>()
            .iter()
            .map(|center| center.rect().expect("the checkbox is laid out"))
            .collect();
        assert_eq!(centred.len(), 2, "a heading and a row checkbox");
        centred.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let rows = [(0, "Name", "Age"), (1, "Ada", "36")].map(|(row, text, numeric)| {
            [
                start_inset(checkbox_cells[row], centred[row]),
                start_inset(cell(&mut t, text), label(&mut t, text)),
                end_inset(cell(&mut t, numeric), label(&mut t, numeric)),
            ]
        });
        let checkbox_column_leads = checkbox_cells[0].left() < cell(&mut t, "Name").left();
        finish_with_its_checkboxes_named(t);
        (checkbox_column_leads, rows)
    };

    // The checkbox margin is 24 before the checkbox and 12 after it, so a
    // checkbox inset from the wrong edge reads 12.
    let insets = [[24.0, 12.0, 24.0], [24.0, 12.0, 24.0]];
    assert_eq!(
        measure(TextDirection::Ltr),
        (true, insets),
        "LTR: the checkbox column on the left, every inset from the left start edge"
    );
    assert_eq!(
        measure(TextDirection::Rtl),
        (false, insets),
        "RTL: the checkbox column on the right, every inset from the mirrored edge"
    );
}

// =============================================================================
// Selection dispatch
// =============================================================================

/// Tristate quirk (`some_checked || checked.unwrap_or(false)`): tapping the heading checkbox while it is in the
/// INDETERMINATE state (some, not all, rows checked) always SELECTS all
/// rows — it never clears them, even though the checkbox's own naive
/// tap-cycle would suggest otherwise. A broken `someChecked ||` (e.g.
/// dropped, or `&&`) flips this assertion.
pub fn heading_checkbox_tap_selects_all_from_the_indeterminate_state() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let selected_recorder = Rc::clone(&log);
    let unselected_recorder = Rc::clone(&log);
    let table = DataTable::new(
        vec![text_column("Name")],
        vec![
            DataRow::new(vec![text_cell("Ada")])
                .selected(true)
                .on_select_changed(move |_ctx, next| {
                    selected_recorder.borrow_mut().push(("Ada", next));
                }),
            DataRow::new(vec![text_cell("Grace")])
                .selected(false)
                .on_select_changed(move |_ctx, next| {
                    unselected_recorder.borrow_mut().push(("Grace", next));
                }),
        ],
    );
    let mut t = mount(ThemeData::light(), table);

    t.tap(&find::text("Select all"));

    let calls = log.borrow().clone();
    assert!(
        !calls.is_empty() && calls.iter().all(|(_, next)| *next),
        "tapping the indeterminate heading checkbox must select every row, got {calls:?}"
    );
    finish_with_its_checkboxes_named(t);
}

/// A table names its checkboxes in the ambient language, where Flutter 3.50.1's `DataTable`
/// leaves them unnamed (`_buildCheckbox`): the heading's from
/// `WidgetsLocalizations::select_all_button_label`, each data row's from `select_row_label`
/// with its 1-based place below the heading. A row without `on_select_changed` shows a
/// checkbox it does not let the user change, named and counted like the others. The English
/// rows read the strings with no `Localizations` above the table and under the global
/// delegate an application installs.
pub fn the_checkboxes_are_named_in_the_ambient_language() {
    use flui_sdk::platform::Locale;
    use flui_sdk::view::ViewExt;
    use flui_sdk::widgets::{
        BoxedLocalizationsDelegate, GlobalWidgetsLocalizationsDelegate, Localizations,
    };

    let table = || {
        DataTable::new(
            vec![text_column("Name")],
            vec![
                DataRow::new(vec![text_cell("Ada")]).on_select_changed(|_ctx, _next| {}),
                DataRow::new(vec![text_cell("Grace")]),
                DataRow::new(vec![text_cell("Linus")]).on_select_changed(|_ctx, _next| {}),
            ],
        )
    };
    let english = ["Select all", "Select row 1", "Select row 2", "Select row 3"];
    for (language, view, expected) in [
        ("English without Localizations", table().boxed(), english),
        (
            "English under the global delegate",
            Localizations::new(
                Locale::try_new("en", None::<&str>).expect("valid English locale"),
                vec![BoxedLocalizationsDelegate::new(
                    GlobalWidgetsLocalizationsDelegate,
                )],
                table(),
            )
            .boxed(),
            english,
        ),
        (
            "German",
            common::in_german(table()),
            [
                "Alle auswählen",
                "Zeile 1 auswählen",
                "Zeile 2 auswählen",
                "Zeile 3 auswählen",
            ],
        ),
    ] {
        let mut t = mount(ThemeData::light(), view);
        let names: Vec<Option<String>> = t
            .find_all(&find::role(Role::CheckBox).all())
            .into_iter()
            .map(|found| found.node.name)
            .collect();
        assert_eq!(
            names,
            expected.map(|name| Some(name.to_owned())),
            "{language}: each checkbox is named"
        );
        t.finish();
    }
}

pub fn a_data_row_min_height_above_default_expands_max_height_without_panicking() {
    let table = DataTable::new(
        vec![text_column("Name")],
        vec![DataRow::new(vec![text_cell("Ada")])],
    )
    .data_row_min_height(64.0);

    let mut t = mount(ThemeData::light(), table);
    let size = t
        .frame()
        .only::<Mounted<RenderTable>>()
        .expect("mounted table")
        .size
        .expect("laid out");
    assert!(
        size.height >= 120.0,
        "56px heading + >=64px data row must lay out to >=120px without clamping min>max, got {size:?}"
    );
    t.finish();
}

/// Among rows that can be selected, one that cannot has the colour of a disabled row, with the
/// column of checkboxes and without it. In a table of which none can, no row is disabled.
pub fn a_row_that_cannot_be_selected_is_disabled_without_checkboxes_too() {
    let disabled = Color::rgb(1, 2, 3);
    for (shows_checkboxes, selectable) in [(true, true), (false, true), (true, false)] {
        let color = WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
            states
                .contains_state(WidgetState::Disabled)
                .then_some(disabled)
        });
        let mut rows = vec![
            DataRow::new(vec![text_cell("Ada")]),
            DataRow::new(vec![text_cell("Grace")]),
        ];
        if selectable {
            rows[0] = rows[0].clone().on_select_changed(|_, _| {});
        }
        let table = DataTable::new(vec![text_column("Name")], rows)
            .show_checkbox_column(shows_checkboxes)
            .data_row_color(color);
        let mut t = mount(ThemeData::light(), table);
        t.pump();
        const GRACE: f64 = 56.0 + 48.0;
        let filled: Vec<f64> = t
            .frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, paint } if paint.color == disabled => Some(rect.top()),
                _ => None,
            })
            .collect();
        let expected: &[f64] = if selectable { &[GRACE] } else { &[] };
        assert_eq!(
            filled, expected,
            "checkboxes: {shows_checkboxes}, selectable: {selectable}"
        );
        if shows_checkboxes {
            let boxes = t.find_all(&find::role(Role::CheckBox).all());
            assert!(boxes.iter().all(|found| found.node.name.is_some()));
        }
        t.finish();
    }
}

/// A column after the first starts half the spacing in, and the last ends at the table's margin.
pub fn a_later_column_starts_half_the_spacing_in() {
    let columns = ["Name", "Town"].map(text_column).to_vec();
    let rows = vec![DataRow::new(vec![text_cell("Ada"), text_cell("London")])];
    let table = DataTable::new(columns, rows)
        .column_spacing(20.0)
        .horizontal_margin(30.0);
    let mut t = mount(ThemeData::light(), table);
    let inset = |t: &mut Tester, text| label(t, text).left() - cell(t, text).left();
    assert_eq!(inset(&mut t, "Name"), 30.0);
    assert_eq!(inset(&mut t, "Town"), 10.0);
    let (town, glyphs) = (cell(&mut t, "Town"), label(&mut t, "London"));
    assert_eq!(town.right() - glyphs.right(), 30.0);
    t.finish();
}

/// Each builder of a look draws as the same field of the theme's `data_table_theme` does, and not
/// as the default.
pub fn each_builder_of_a_look_does_what_the_field_of_the_theme_does() {
    type Build = fn(DataTable) -> DataTable;
    type Look = fn(&mut DataTableThemeData);
    let cases: [(&str, Build, Look); 12] = [
        (
            "decoration",
            |table| table.decoration(BoxDecoration::with_color(Color::RED)),
            |look| look.decoration = Some(BoxDecoration::with_color(Color::RED).into()),
        ),
        (
            "data_row_color",
            |table| table.data_row_color(WidgetStateProperty::all(Some(Color::RED))),
            |look| look.data_row_color = Some(WidgetStateProperty::all(Some(Color::RED))),
        ),
        (
            "data_row_min_height",
            |table| table.data_row_min_height(70.0),
            |look| look.data_row_min_height = Some(70.0),
        ),
        (
            "data_row_max_height",
            |table| table.data_row_max_height(70.0),
            |look| look.data_row_max_height = Some(70.0),
        ),
        (
            "data_text_style",
            |table| table.data_text_style(TextStyle::new().with_font_size(20.0)),
            |look| look.data_text_style = Some(TextStyle::new().with_font_size(20.0)),
        ),
        (
            "heading_row_color",
            |table| table.heading_row_color(WidgetStateProperty::all(Some(Color::RED))),
            |look| look.heading_row_color = Some(WidgetStateProperty::all(Some(Color::RED))),
        ),
        (
            "heading_row_height",
            |table| table.heading_row_height(70.0),
            |look| look.heading_row_height = Some(70.0),
        ),
        (
            "heading_text_style",
            |table| table.heading_text_style(TextStyle::new().with_font_size(20.0)),
            |look| look.heading_text_style = Some(TextStyle::new().with_font_size(20.0)),
        ),
        (
            "horizontal_margin",
            |table| table.horizontal_margin(30.0),
            |look| look.horizontal_margin = Some(30.0),
        ),
        (
            "column_spacing",
            |table| table.column_spacing(30.0),
            |look| look.column_spacing = Some(30.0),
        ),
        (
            "divider_thickness",
            |table| table.divider_thickness(5.0),
            |look| look.divider_thickness = Some(5.0),
        ),
        (
            "checkbox_horizontal_margin",
            |table| table.checkbox_horizontal_margin(30.0),
            |look| look.checkbox_horizontal_margin = Some(30.0),
        ),
    ];
    let drawn = |build: Build, look: Look| {
        let mut theme = ThemeData::light();
        look(theme.data_table_theme.get_or_insert_default());
        let columns = ["Name", "Town"].map(text_column).to_vec();
        let row = |name, town| DataRow::new(vec![text_cell(name), text_cell(town)]);
        let rows = vec![
            row("Ada", "London").on_select_changed(|_, _| {}),
            row("Grace", "New York"),
        ];
        let mut t = mount(theme, build(DataTable::new(columns, rows)));
        t.pump();
        let drawn: Vec<String> = t
            .frame()
            .draw_list()
            .iter()
            .map(|command| format!("{command:?}"))
            .collect();
        finish_with_its_checkboxes_named(t);
        drawn
    };
    let plain = drawn(|table| table, |_| {});
    for (field, build, look) in cases {
        let built = drawn(build, |_| {});
        assert_ne!(built, plain, "{field} changes nothing");
        assert_eq!(built, drawn(|table| table, look), "{field}");
    }
}

/// A selected row has the primary colour at 8%, and the others none. A divider is over each row but
/// the first, or under every row when the table asks for a bottom border.
pub fn a_selected_row_is_tinted_and_the_rows_are_divided() {
    let theme = ThemeData::light();
    let tint = theme.color_scheme.primary.with_opacity(0.08);
    let divider = theme.color_scheme.outline_variant;
    for (has_bottom_border, dividers) in
        [(false, vec![56.0, 104.0]), (true, vec![56.0, 104.0, 152.0])]
    {
        let rows = vec![
            DataRow::new(vec![text_cell("Ada")]),
            DataRow::new(vec![text_cell("Grace")]).selected(true),
        ];
        let table = DataTable::new(vec![text_column("Name")], rows);
        let mut t = mount(
            ThemeData::light(),
            table.show_bottom_border(has_bottom_border),
        );
        t.pump();
        let list = t.frame().draw_list();
        let (mut tinted, mut divided) = (Vec::new(), Vec::new());
        for command in &list {
            match &command.op {
                DrawOp::Rect { rect, paint } if paint.color == tint => tinted.push(rect.top()),
                DrawOp::Rect { rect, paint } if paint.color == divider => divided.push(rect.top()),
                DrawOp::Line { p1, paint, .. } if paint.color == divider => divided.push(p1.y),
                _ => {}
            }
        }
        assert_eq!(tinted, [104.0]);
        let near = |(at, expected): (&f64, &f64)| (at - expected).abs() <= 1.0;
        assert!(
            divided.len() == dividers.len() && divided.iter().zip(&dividers).all(near),
            "{divided:?} for {dividers:?}"
        );
        t.finish();
    }
}

/// The heading's checkbox shows whether none, some or all of the rows that can be selected are, and
/// a tap on it calls the rows it changes.
pub fn the_heading_checkbox_sums_up_the_rows() {
    for (selected, state, calls) in [
        ([false, false], Checked::False, vec![(0, true), (1, true)]),
        ([true, false], Checked::Mixed, vec![(1, true)]),
        ([true, true], Checked::True, vec![(0, false), (1, false)]),
    ] {
        let called = Rc::new(RefCell::new(Vec::new()));
        let mut rows: Vec<DataRow> = selected
            .into_iter()
            .enumerate()
            .map(|(index, selected)| {
                let called = Rc::clone(&called);
                DataRow::new(vec![text_cell("Ada")])
                    .selected(selected)
                    .on_select_changed(move |_, next| called.borrow_mut().push((index, next)))
            })
            .collect();
        // One that cannot be selected is in no sum.
        rows.push(DataRow::new(vec![text_cell("Ada")]));
        let table = DataTable::new(vec![text_column("Name")], rows);
        let mut t = mount(ThemeData::light(), table);
        let boxes = t.find_all(&find::role(Role::CheckBox).all());
        assert_eq!(boxes[0].node.checked, Some(state), "{selected:?}");
        t.tap(&find::text("Select all"));
        assert_eq!(*called.borrow(), calls, "{selected:?}");
        finish_with_its_checkboxes_named(t);
    }
}

/// A text wider than its column goes on in another line, in the heading and in a row.
pub fn a_text_wider_than_its_column_wraps() {
    let long = "a text of several words";
    let column = text_column(long).column_width(TrackSize::Fixed(120.0));
    let row = DataRow::new(vec![text_cell(long)]);
    let table = DataTable::new(vec![column], vec![row])
        .heading_row_height(80.0)
        .data_row_max_height(80.0);
    let mut t = mount(ThemeData::light(), table);
    let lines = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
        let painter = paragraph.painter();
        let hidden = painter.hidden_text().count();
        (painter.line_metrics().len() > 1, hidden)
    });
    let lines: Vec<_> = lines.into_iter().map(|(_, lines)| lines).collect();
    assert_eq!(lines, [(true, 0), (true, 0)]);
    t.finish();
}

/// The log tells of rows that do not have a cell for each column, and of no others.
pub fn only_rows_of_another_length_are_told_of() {
    let table = |cells: usize| {
        let cells = (0..cells).map(|_| text_cell("Ada")).collect();
        DataTable::new(vec![text_column("Name")], vec![DataRow::new(cells)])
    };
    for (cells, warnings) in [(0, 1), (1, 0), (2, 1)] {
        let (_, log) = capture(|| table(cells));
        let told = log.count_containing("one cell per column");
        assert_eq!(told, warnings, "{cells} cells: {log}");
    }
}

/// A row and the heading are as tall as their wrapped text needs, and no taller than a height the
/// application gives.
///
/// Red-check: keep a row, or the heading, at its least height.
/// ```diff
/// src/data_table/table_look.rs
/// -        .unwrap_or_else(|| grown(DEFAULT_DATA_ROW_HEIGHT))
/// +        .unwrap_or(DEFAULT_DATA_ROW_HEIGHT)
/// ```
/// ```diff
/// src/data_table/table_look.rs
/// -        given_heading_height.unwrap_or_else(|| grown(DEFAULT_HEADING_ROW_HEIGHT));
/// +        given_heading_height.unwrap_or(DEFAULT_HEADING_ROW_HEIGHT);
/// ```
pub fn a_row_is_as_tall_as_its_wrapped_text() {
    let long = "one two three four five six seven eight nine ten eleven twelve";
    let heading = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda";
    let table = || {
        let column = text_column(heading).column_width(TrackSize::Fixed(120.0));
        let rows = vec![DataRow::new(vec![text_cell(long)])];
        DataTable::new(vec![column], rows)
    };
    let mut t = mount(ThemeData::light(), table());
    for (text, least) in [(heading, 56.0), (long, 48.0)] {
        let (cell, glyphs) = (cell(&mut t, text), label(&mut t, text));
        assert!(glyphs.height() > least, "{text}: {glyphs:?} wraps");
        assert!(
            cell.top() <= glyphs.top() && glyphs.bottom() <= cell.bottom(),
            "{text}: {glyphs:?} in {cell:?}"
        );
    }
    t.finish();

    let given = table().heading_row_height(60.0).data_row_max_height(50.0);
    let mut t = mount(ThemeData::light(), given);
    assert_eq!(cell(&mut t, heading).height(), 60.0);
    assert_eq!(cell(&mut t, long).height(), 50.0);
    t.finish_unchecked("the heights the application gave cut the text");
}

/// A table wraps its text in its window first, and one that is still wider is scrolled sideways to
/// its last column.
///
/// Red-check: lay the table out as wide as its lines; scroll it along the other axis.
/// ```diff
/// src/data_table.rs
/// -            .wraps_first(true)
/// ```
/// ```diff
/// src/data_table.rs
/// -            .scroll_direction(Axis::Horizontal)
/// +            .scroll_direction(Axis::Vertical)
/// ```
pub fn a_table_wider_than_its_window_scrolls_to_its_last_column() {
    let sides = |t: &mut Tester| {
        let table = t.frame().only::<Mounted<RenderTable>>().expect("one table");
        let table = table.rect().expect("laid out");
        (table.left(), table.right())
    };
    let long = "a text of so many words that they do not stand in one line of this window";
    let table = DataTable::new(
        vec![text_column("Name"), text_column("Town")],
        vec![DataRow::new(vec![text_cell(long), text_cell("London")])],
    );
    let mut t = mount(ThemeData::light(), table);
    assert_eq!(sides(&mut t), (0.0, 400.0), "the text wraps");
    t.finish();

    let columns = ["Name", "Town", "Total"]
        .map(|label| text_column(label).column_width(TrackSize::Fixed(200.0)));
    let row = DataRow::new(["Ada", "London", "12"].map(text_cell).to_vec());
    let mut t = mount(
        ThemeData::light(),
        DataTable::new(columns.to_vec(), vec![row]),
    );
    assert_eq!(sides(&mut t), (0.0, 600.0), "past the window");
    let finger = HeldPointer::touch();
    let at = |x: f64| LogicalPoint { x, y: 80.0 };
    finger.press(&mut t, at(350.0));
    finger.sweep(&mut t, &[at(250.0), at(150.0), at(50.0)]);
    finger.release(&mut t);
    assert_eq!(sides(&mut t), (-200.0, 400.0), "the last column shows");
    t.finish();
}

/// A tap at the edge of a row selects it, though the cell there is shorter than its row.
///
/// Red-check: leave a cell as tall as its content, in the middle of its row.
/// ```diff
/// src/data_table.rs
/// -            .default_vertical_alignment(TableCellVerticalAlignment::IntrinsicHeight);
/// +            .default_vertical_alignment(TableCellVerticalAlignment::Middle);
/// ```
pub fn a_tap_at_the_edge_of_a_grown_row_selects_it() {
    let selected = Rc::new(Cell::new(false));
    let told = Rc::clone(&selected);
    let long = "one two three four five six seven eight nine ten eleven twelve";
    let columns = ["Notes", "Name"]
        .map(|label| text_column(label).column_width(TrackSize::Fixed(120.0)))
        .to_vec();
    let row = DataRow::new(vec![text_cell(long), text_cell("Ada")])
        .on_select_changed(move |_ctx, select| told.set(select));
    let table = DataTable::new(columns, vec![row]).show_checkbox_column(false);
    let mut t = mount(ThemeData::light(), table);
    let (tall, name) = (cell(&mut t, long), label(&mut t, "Ada"));
    assert!(tall.height() > 100.0, "{tall:?}");
    assert!((name.center().y - tall.center().y).abs() < 1.0, "centred");
    let edge = LogicalPoint {
        x: name.center().x,
        y: tall.top() + 4.0,
    };
    t.perform(&tap_at(edge));
    assert!(selected.get());
    t.finish();
}
