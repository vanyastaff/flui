//! `SliverDataTable` in a page: it looks as a `DataTable` does, builds what the window shows, and
//! selects by what the application says (ADR-0538).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_material::{
    DataCell, DataColumn, DataRow, DataTable, DataTableThemeData, RowSelection, SliverDataTable,
    Theme, ThemeData,
};
use flui_objects::{RenderAlign, RenderParagraph};
use flui_painting::BoxShape;
use flui_protocol::wire::{CheckedState, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::{TextDirection, ValueKey};
use flui_sdk::geometry::{Offset, Radius, Rect, Size};
use flui_sdk::painting::styling::{
    Border, BorderDirectional, BorderRadius, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
    Color, DecorationGeometry, Gradient, LinearGradient,
};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::painting::{Alignment, DrawOp};
use flui_sdk::rendering::objects::TrackSize;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Container, CustomScrollView, Directionality, RevealAlignment, SliverTableController, Text,
};
use flui_sdk::widgets::{WidgetState, WidgetStateProperty, WidgetStates};
use flui_testing::fixture::Constrain;
use flui_testing::log_capture::capture;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

const WINDOW: f64 = 400.0;

fn text_column(label: &str) -> DataColumn {
    DataColumn::new(Text::new(label.to_owned()))
}

fn text_cell(label: impl Into<String>) -> DataCell {
    DataCell::new(Text::new(label.into()))
}

/// A column of names and one of numbers.
fn columns() -> Vec<DataColumn> {
    vec![text_column("Name"), text_column("Age").numeric(true)]
}

fn row(index: usize) -> DataRow {
    DataRow::new(vec![
        text_cell(format!("Row {index}")),
        text_cell((100 + index).to_string()),
    ])
}

/// `view` under `theme`, as wide and as tall as the window at most.
fn boxed_page(theme: ThemeData, view: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(WINDOW, WINDOW)).child(Theme::new(theme, view))
}

fn page(theme: ThemeData, table: SliverDataTable) -> Constrain {
    boxed_page(theme, CustomScrollView::new((table,)))
}

fn window(view: impl IntoView) -> Tester {
    let mut t = Tester::mount_in(view, TestWindow::new(WindowSpec::new(400, 400)));
    t.pump();
    t
}

fn mount(table: SliverDataTable) -> Tester {
    window(page(ThemeData::light(), table))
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

/// What each paragraph shows, with a `…` where an ellipsis stands for the rest, and its lines.
fn shown(t: &mut Tester) -> Vec<(String, usize)> {
    let read = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
        let painter = paragraph.painter();
        let mut text = painter
            .text()
            .expect("a paragraph has a text")
            .to_plain_text()
            .to_string();
        let hidden: Vec<_> = painter.hidden_text().collect();
        for range in hidden.into_iter().rev() {
            text.replace_range(range, "…");
        }
        (text, painter.line_metrics().len())
    });
    read.into_iter().map(|(_, shown)| shown).collect()
}

/// The name and the state of each checkbox, from the heading down.
fn checkboxes(t: &mut Tester) -> Vec<(String, Option<CheckedState>)> {
    t.find_all(&find::role(Role::CheckBox).all())
        .into_iter()
        .map(|found| {
            let name = found.node.name.expect("each checkbox is named");
            (name, found.node.checked)
        })
        .collect()
}

/// The columns, the heights, the insets of the texts and the places of the checkboxes are those
/// of a `DataTable` of the same rows, under the defaults and under a style of its own.
#[test]
fn a_lazy_table_stands_where_a_data_table_does() {
    let styled = DataTableThemeData {
        data_row_min_height: Some(60.0),
        data_row_max_height: Some(60.0),
        heading_row_height: Some(70.0),
        horizontal_margin: Some(10.0),
        column_spacing: Some(20.0),
        checkbox_horizontal_margin: Some(8.0),
        data_text_style: Some(TextStyle::new().with_font_size(18.0)),
        ..DataTableThemeData::default()
    };
    let rows = || (0..3).map(|index| row(index).on_select_changed(|_, _| {}));
    let places = |t: &mut Tester| {
        let mut centred: Vec<Rect> = t
            .frame()
            .render_all::<Mounted<RenderAlign>>()
            .iter()
            .map(|center| center.rect().expect("the checkbox is laid out"))
            .collect();
        centred.sort_by(|a, b| a.top().total_cmp(&b.top()));
        assert_eq!(
            centred.len(),
            4,
            "a checkbox in the heading and in each row"
        );
        let texts = ["Name", "Age", "Row 0", "100", "Row 2", "102"];
        let texts: Vec<_> = texts
            .iter()
            .map(|text| (cell(t, text), label(t, text)))
            .collect();
        let divider = ThemeData::light().color_scheme.outline_variant;
        let mut dividers: Vec<f64> = t
            .frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Line { p1, paint, .. } if paint.color == divider => {
                    Some(command.transform.transform_point(p1.x, p1.y).1)
                }
                DrawOp::Rect { rect, paint } if paint.color == divider => {
                    Some(command.transform.transform_rect(rect).top())
                }
                _ => None,
            })
            .collect();
        dividers.sort_by(f64::total_cmp);
        assert_ne!(dividers, [] as [f64; 0]);
        (centred, texts, dividers)
    };
    let cases = [
        ("the defaults", None, TextDirection::Ltr, false),
        ("a style", Some(styled.clone()), TextDirection::Ltr, true),
        ("right to left", Some(styled), TextDirection::Rtl, false),
    ];
    for (name, theme_table, direction, bottom) in cases {
        let theme = || {
            let mut theme = ThemeData::light();
            theme.data_table_theme.clone_from(&theme_table);
            theme
        };
        let mut eager = window(Directionality::new(
            direction,
            boxed_page(
                theme(),
                DataTable::new(columns(), rows().collect()).show_bottom_border(bottom),
            ),
        ));
        let expected = places(&mut eager);
        eager.finish();

        let table = SliverDataTable::new(columns(), 3, move |index| {
            row(index).on_select_changed(|_, _| {})
        })
        .selection(RowSelection::None)
        .show_bottom_border(bottom)
        .on_select_all(|_, _| {});
        let mut lazy = window(Directionality::new(direction, page(theme(), table)));
        assert_eq!(places(&mut lazy), expected, "{name}");
        lazy.finish();
    }
}

/// Of many rows those near the window are built, and the heading stays while they pass under it.
#[test]
fn only_the_rows_near_the_window_are_built() {
    let built = Rc::new(RefCell::new(Vec::new()));
    let controller = SliverTableController::new();
    let table = SliverDataTable::new(columns(), 3_000, {
        let built = Rc::clone(&built);
        move |index| {
            built.borrow_mut().push(index);
            row(index)
        }
    })
    .controller(controller.clone())
    .semantics_label("People");
    let mut t = mount(table);
    assert!(built.borrow().iter().all(|index| *index < 30), "{built:?}");
    let heading = cell(&mut t, "Name");
    assert_eq!((heading.top(), heading.height()), (0.0, 56.0));
    assert_eq!(cell(&mut t, "Row 0").height(), 48.0);
    let tables = t.find_all(&find::role(Role::Table).all());
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].node.name.as_deref(), Some("People"));

    built.borrow_mut().clear();
    controller
        .reveal(2_000, RevealAlignment::Leading)
        .expect("the table is laid out");
    t.pump();
    t.pump();
    assert!(
        built
            .borrow()
            .iter()
            .all(|index| (1_980..2_030).contains(index)),
        "{built:?}"
    );
    assert_eq!(cell(&mut t, "Name"), heading, "the heading stays");
    assert_eq!(cell(&mut t, "Row 2000").top(), 56.0, "below the heading");
    t.finish();
}

/// A text that is longer than its cell ends in an ellipsis on one line, and assistive technology
/// reads the whole of it. A text that names its own overflow keeps it. A heading takes the lines
/// that its height has room for.
#[test]
fn a_cell_wider_than_its_column_ends_in_an_ellipsis() {
    const LONG: &str = "A name that is much longer than the column it stands in";
    let table = SliverDataTable::new(
        vec![
            text_column(&"A heading of many words. ".repeat(8))
                .column_width(TrackSize::Fixed(200.0)),
        ],
        2,
        |index| match index {
            0 => DataRow::new(vec![text_cell(LONG)]),
            _ => DataRow::new(vec![text_cell("Short")]),
        },
    );
    let mut t = mount(table);
    let texts = shown(&mut t);
    let (cut, lines) = texts
        .iter()
        .find(|(text, _)| text.starts_with("A name"))
        .expect("the long name is shown");
    assert!(cut.ends_with('…') && cut.len() < LONG.len(), "{cut}");
    assert_eq!(*lines, 1);
    assert!(texts.contains(&("Short".to_owned(), 1)), "{texts:?}");
    let heading = texts.iter().find(|(text, _)| text.starts_with("A heading"));
    let (cut, lines) = heading.expect("the heading is shown");
    assert!(
        cut.ends_with('…') && *lines == 2,
        "as many lines as it has room for: {texts:?}"
    );
    assert_eq!(cell(&mut t, LONG).height(), 48.0, "found by its whole name");
    t.finish();
}

/// Where the style lets a row grow, it is as tall as its tallest cell and never less than the
/// least height; the text wraps.
#[test]
fn a_row_of_a_taller_style_grows_with_its_text() {
    let table = SliverDataTable::new(
        vec![text_column("Note").column_width(TrackSize::Fixed(200.0))],
        2,
        |index| {
            let words = if index == 0 { 60 } else { 1 };
            DataRow::new(vec![text_cell(vec!["word"; words].join(" "))])
        },
    )
    .style(DataTableThemeData {
        data_row_min_height: Some(30.0),
        data_row_max_height: Some(f64::INFINITY),
        ..DataTableThemeData::default()
    });
    let mut t = mount(table);
    let tall = cell(&mut t, &vec!["word"; 60].join(" "));
    assert!(tall.height() > 100.0, "{tall:?}");
    let short = cell(&mut t, "word");
    assert_eq!((short.top(), short.height()), (tall.bottom(), 30.0));
    t.finish();
}

/// The checkbox of the heading shows what the application says, not what the built rows are, and
/// asks for all the rows unless they all are selected. With no handler the heading has none.
#[test]
fn the_header_checkbox_shows_the_stated_selection_and_only_with_a_handler() {
    let table = |selection| {
        SliverDataTable::new(columns(), 2, |index| {
            row(index).selected(index == 0).on_select_changed(|_, _| {})
        })
        .selection(selection)
    };
    let rows = [
        ("Select row 1".to_owned(), Some(CheckedState::True)),
        ("Select row 2".to_owned(), Some(CheckedState::False)),
    ];
    for (selection, state, asks) in [
        (RowSelection::None, CheckedState::False, true),
        (RowSelection::Some, CheckedState::Mixed, true),
        (RowSelection::All, CheckedState::True, false),
    ] {
        let asked = Rc::new(Cell::new(None));
        let handler = Rc::clone(&asked);
        let mut t = mount(table(selection).on_select_all(move |_, all| handler.set(Some(all))));
        let mut expected = vec![("Select all".to_owned(), Some(state))];
        expected.extend(rows.clone());
        assert_eq!(checkboxes(&mut t), expected, "{selection:?}");
        t.tap(&find::text("Select all"));
        assert_eq!(asked.get(), Some(asks), "{selection:?}");
        t.finish();

        let mut t = mount(table(selection));
        assert_eq!(checkboxes(&mut t), rows, "{selection:?} without a handler");
        t.finish();
    }
}

/// A tap on a row asks for the other state of that row, by its checkbox and by a cell.
#[test]
fn a_tap_on_a_row_selects_it() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let handler = Rc::clone(&asked);
    let table = SliverDataTable::new(columns(), 3, move |index| {
        let asked = Rc::clone(&handler);
        row(index)
            .selected(index == 1)
            .on_select_changed(move |_, next| asked.borrow_mut().push((index, next)))
    })
    .selection(RowSelection::Some);
    let mut t = mount(table);
    t.tap(&find::text("Row 1"));
    t.tap(&find::text("Select row 3"));
    assert_eq!(*asked.borrow(), [(1, false), (2, true)]);
    let states: Vec<_> = checkboxes(&mut t)
        .into_iter()
        .map(|(_, state)| state)
        .collect();
    let [off, on] = [Some(CheckedState::False), Some(CheckedState::True)];
    assert_eq!(
        states,
        [off, on, off],
        "the application has not changed its data"
    );
    t.finish();
}

/// The rows pass under the heading, so a colour that lets them through is laid over the surface.
#[test]
fn the_heading_hides_the_rows_under_it() {
    let theme = ThemeData::light();
    let surface = theme.color_scheme.surface;
    let tint = Color::rgba(255, 0, 0, 64);
    let ramp = LinearGradient::new(
        Alignment::TOP_LEFT,
        Alignment::TOP_RIGHT,
        [Color::RED, Color::BLUE],
    );
    // Its colour is not drawn where it has a gradient.
    let gradient =
        BoxDecoration::with_color(Color::GREEN).set_gradient(Some(Gradient::Linear(ramp)));
    for (color, decoration, expected) in [
        (None, None, surface),
        (Some(tint), None, tint.blend_over(surface)),
        (Some(tint), Some(gradient), tint.blend_over(surface)),
    ] {
        let style = DataTableThemeData {
            heading_row_color: color.map(|color| WidgetStateProperty::all(Some(color))),
            decoration: decoration.map(Into::into),
            ..DataTableThemeData::default()
        };
        let mut t = mount(SliverDataTable::new(columns(), 3, row).style(style));
        let behind = t.frame().draw_list().iter().any(|command| {
            matches!(&command.op, DrawOp::Rect { rect, paint }
                if paint.color == expected && rect.height() == 56.0)
        });
        assert!(expected.is_opaque() && behind, "{color:?}");
        t.finish();
    }
}

/// The columns stay as the first window measured them, until the data says that it is another or
/// the look of the cells changes.
#[test]
fn the_columns_are_measured_again_for_other_data_and_another_look() {
    let table = |name: &'static str, version: u32, look: DataTableThemeData| {
        let columns = vec![
            text_column("Id"),
            text_column("A heading"),
            text_column("Note"),
        ];
        SliverDataTable::new(columns, 50, move |_| {
            DataRow::new(vec![text_cell("-"), text_cell(name), text_cell("-")])
        })
        .measured_by(version)
        .style(look)
    };
    // The one in the middle has no margin of the table, which takes from it.
    let width = |t: &mut Tester| cell(t, "A heading").width();
    let show = |t: &mut Tester, table| {
        t.replace_root(page(ThemeData::light(), table));
        t.pump();
    };
    let plain = DataTableThemeData::default;
    let (short, long) = ("A name", "A name of some more length");
    let mut t = mount(table(short, 0, plain()));
    let first = width(&mut t);
    show(&mut t, table(long, 0, plain()));
    assert_eq!(width(&mut t), first, "the same data by its version");
    show(&mut t, table(long, 1, plain()));
    let second = width(&mut t);
    assert!(second > first, "{second} for other data");
    t.finish();

    let large = || Some(TextStyle::new().with_font_size(30.0));
    let data_text = DataTableThemeData {
        data_text_style: large(),
        ..plain()
    };
    let heading_text = DataTableThemeData {
        heading_text_style: large(),
        ..plain()
    };
    let margin = DataTableThemeData {
        horizontal_margin: Some(60.0),
        ..plain()
    };
    let spacing = DataTableThemeData {
        column_spacing: Some(90.0),
        ..plain()
    };
    for look in [data_text, heading_text, margin, spacing] {
        let mut t = mount(table(short, 0, plain()));
        show(&mut t, table(short, 0, look.clone()));
        let other = width(&mut t);
        assert_ne!(other, first, "{look:?}");
        t.finish();
    }
}

/// `widest` names a value of a row that is not built, and is not shown.
#[test]
fn the_widest_values_widen_the_columns() {
    let table = || SliverDataTable::new(columns(), 3_000, row);
    let mut t = mount(table());
    let without = cell(&mut t, "Age").width();
    t.finish();
    let mut t = mount(table().widest(vec![text_cell("9"), text_cell("one million and one")]));
    assert!(cell(&mut t, "Age").width() > without);
    let shown = t.find_all(&find::text("one million and one").all());
    assert_eq!(shown.len(), 0, "{shown:?}");
    t.finish();
}

/// A row with too few cells gets empty ones, and one with too many loses the rest. The log says it once
/// for the rows that a build of the table brings.
#[test]
fn a_row_with_another_number_of_cells_is_squared_up() {
    let table = SliverDataTable::new(columns(), 3, |index| match index {
        0 => DataRow::new(vec![text_cell("Short")]),
        _ => DataRow::new(vec![text_cell("Long"), text_cell("1"), text_cell("Extra")]),
    });
    let ((t, texts), log) = capture(|| {
        let mut t = mount(table);
        let texts: Vec<String> = shown(&mut t).into_iter().map(|(text, _)| text).collect();
        (t, texts)
    });
    assert_eq!(texts, ["Name", "Age", "Short", "Long", "1", "Long", "1"]);
    assert_eq!(log.count_containing("one cell per column"), 1, "{log}");
    t.finish();
}

/// A name that logs each state made for it, and shows the one its state was made for.
#[derive(Clone, StatefulView)]
struct Name {
    name: usize,
    made: Rc<RefCell<Vec<usize>>>,
}

struct NameState(usize);

impl StatefulView for Name {
    type State = NameState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> NameState {
        self.made.borrow_mut().push(self.name);
        NameState(self.name)
    }
}

impl ViewState<Name> for NameState {
    fn build(&self, _view: &Name, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("Row {}", self.0))
    }
}

/// A row with a key keeps its state where a sort takes it, and the keys of the keyboard reach the
/// rows that are not built.
#[test]
fn a_row_keeps_its_state_through_a_sort_and_the_keyboard_reaches_every_row() {
    let made = Rc::new(RefCell::new(Vec::new()));
    let table = |order: Rc<[usize]>| {
        let (made, now) = (Rc::clone(&made), Rc::clone(&order));
        let rows = move |index: usize| {
            let (name, made) = (order[index], Rc::clone(&made));
            DataRow::new(vec![DataCell::new(Name { name, made })]).key(ValueKey::new(name))
        };
        SliverDataTable::new(vec![text_column("Name")], now.len(), rows)
            .find_index_by_key(move |key| {
                let key = (key as &dyn Any).downcast_ref::<ValueKey<usize>>()?;
                now.iter().position(|name| name == key.value())
            })
            .focusable(true)
    };
    let mut t = mount(table((0..100).collect()));
    let sorted: Rc<[usize]> = [3, 1, 2, 0].into_iter().chain(4..100).collect();
    t.replace_root(page(ThemeData::light(), table(sorted)));
    t.pump();
    let first = cell(&mut t, "Row 3").top();
    assert_eq!(first, 56.0, "the rows are sorted");
    for name in 0..4 {
        let states = made.borrow().iter().filter(|made| **made == name).count();
        assert_eq!(states, 1, "row {name}");
    }

    t.press_keys(&["Tab", "End"]);
    t.wait_settled();
    assert_eq!(cell(&mut t, "Row 99").bottom(), WINDOW);
    t.finish();
}

/// Each heading is one column header, named by its label, and not one inside another.
#[test]
fn each_heading_is_one_column_header() {
    let mut t = mount(SliverDataTable::new(columns(), 3, row));
    let headers = t.find_all(&find::role(Role::ColumnHeader).all());
    let names: Vec<_> = headers
        .iter()
        .map(|found| found.node.name.as_deref())
        .collect();
    assert_eq!(names, [Some("Name"), Some("Age")]);
    t.finish();
}

/// A colour of the decoration shows under the heading's, and its border is drawn over the cells.
#[test]
fn the_decoration_shows_at_the_heading() {
    let surface = ThemeData::light().color_scheme.surface;
    let (fill, tint) = (Color::rgba(0, 0, 255, 128), Color::rgba(255, 0, 0, 64));
    let edge = Color::rgb(0, 128, 0);
    let style = DataTableThemeData {
        heading_row_color: Some(WidgetStateProperty::all(Some(tint))),
        decoration: Some(
            BoxDecoration::with_color(fill)
                .set_border(Some(Border::all(BorderSide::new(
                    edge,
                    1.0,
                    BorderStyle::Solid,
                ))))
                .into(),
        ),
        ..DataTableThemeData::default()
    };
    let mut t = mount(SliverDataTable::new(columns(), 3, row).style(style));
    let ops: Vec<DrawOp> = t
        .frame()
        .draw_list()
        .iter()
        .map(|command| command.op.clone())
        .collect();
    let heading = tint.blend_over(fill.blend_over(surface));
    let heading = ops.iter().position(|op| {
        matches!(op, DrawOp::Rect { rect, paint }
            if paint.color == heading && rect.height() == 56.0)
    });
    let border = ops.iter().rposition(|op| match op {
        DrawOp::Line { paint, .. }
        | DrawOp::Rect { paint, .. }
        | DrawOp::RRect { paint, .. }
        | DrawOp::DRRect { paint, .. }
        | DrawOp::Path { paint, .. } => paint.color == edge,
        _ => false,
    });
    let (heading, border) = (heading.expect("a heading"), border.expect("a border"));
    assert!(heading < border, "{heading} then {border}: {ops:?}");
    t.finish();
}

/// A decoration is drawn as around a box of the size of the table: its shape, its radius, and a
/// shadow inside its border.
#[test]
fn a_decoration_is_drawn_as_around_a_box() {
    let side = BorderSide::new(Color::rgb(0, 128, 0), 4.0, BorderStyle::Solid);
    let bordered = BoxDecoration::with_color(Color::RED).set_border(Some(Border::all(side)));
    let shadow = BoxShadow::new(Color::BLUE, Offset::new(1.0, 1.0), 3.0, 0.0);
    let ramp = LinearGradient::new(
        Alignment::TOP_LEFT,
        Alignment::TOP_RIGHT,
        [Color::RED, Color::BLUE],
    );
    // A shadow inside the box draws the border twice: it starts at its inner edge.
    let cases = [
        bordered.clone(),
        bordered.clone().set_shape(BoxShape::Circle),
        bordered.clone().set_gradient(Some(Gradient::Linear(ramp))),
        bordered.clone().set_box_shadow(Some(vec![shadow])),
        bordered
            .clone()
            .set_border_radius(Some(BorderRadius::all(Radius::circular(12.0)))),
        bordered.set_box_shadow(Some(vec![shadow.with_inset(true)])),
    ];
    let drawn = |t: &mut Tester| -> Vec<String> {
        let list = t.frame().draw_list();
        list.iter().map(|command| format!("{command:?}")).collect()
    };
    for decoration in cases {
        let boxed = Container::new().width(WINDOW).height(200.0);
        let boxed = boxed.decoration(decoration.clone());
        let mut t = window(boxed_page(ThemeData::light(), boxed));
        let expected = drawn(&mut t);
        assert_ne!(expected, [] as [String; 0]);
        t.finish();

        let table = SliverDataTable::new(columns(), 3, row).style(DataTableThemeData {
            decoration: Some(decoration.clone().into()),
            ..DataTableThemeData::default()
        });
        let mut t = mount(table);
        assert_eq!(cell(&mut t, "Row 2").bottom(), 200.0);
        let drawn = drawn(&mut t);
        for command in expected {
            let times = drawn.iter().filter(|drawn| **drawn == command).count();
            let most = if is_inset(&decoration) { 2 } else { 1 };
            assert!(
                (1..=most).contains(&times),
                "{times} times {command} of {decoration:?}"
            );
        }
        t.finish();
    }
}

/// A decoration that comes or goes keeps the state of the rows.
#[test]
fn a_decoration_that_comes_keeps_the_rows() {
    let made = Rc::new(RefCell::new(Vec::new()));
    let table = |decoration: Option<BoxDecoration>| {
        let made = Rc::clone(&made);
        SliverDataTable::new(vec![text_column("Name")], 3, move |name| {
            let made = Rc::clone(&made);
            DataRow::new(vec![DataCell::new(Name { name, made })])
        })
        .style(DataTableThemeData {
            decoration: decoration.map(Into::into),
            ..DataTableThemeData::default()
        })
    };
    let mut t = mount(table(None));
    let first = made.borrow().clone();
    for decoration in [Some(BoxDecoration::with_color(Color::RED)), None] {
        t.replace_root(page(ThemeData::light(), table(decoration)));
        t.pump();
    }
    assert_eq!(*made.borrow(), first);
    t.finish();
}

/// A row of no height is as tall as by default, and so are its cells. One with no least height
/// alone is as tall as its text.
#[test]
fn a_row_of_no_height_is_as_tall_as_by_default() {
    let rows = |most: f64| {
        let table = SliverDataTable::new(columns(), 2, row).style(DataTableThemeData {
            data_row_min_height: Some(0.0),
            data_row_max_height: Some(most),
            ..DataTableThemeData::default()
        });
        let mut t = mount(table);
        let (cell, glyphs) = (cell(&mut t, "Row 0"), label(&mut t, "Row 0"));
        assert!(glyphs.height() > 10.0, "{glyphs:?}");
        t.finish();
        (cell.height(), glyphs.height())
    };
    assert_eq!(rows(0.0).0, 48.0);
    let (tall, text) = rows(f64::INFINITY);
    assert!((tall - text).abs() < 1.0, "{tall} for a text of {text}");
}

fn is_inset(decoration: &BoxDecoration) -> bool {
    let mut shadows = decoration.box_shadow.iter().flatten();
    shadows.any(|shadow| shadow.inset)
}

/// The rows of a table that states no selection are not disabled, and those of one that states it are
/// when they cannot be selected.
#[test]
fn a_row_is_disabled_in_a_table_with_a_selection_alone() {
    let disabled = Color::rgb(1, 2, 3);
    for (selection, expected) in [(None, 0), (Some(RowSelection::None), 2)] {
        let color = WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
            let is_disabled = states.contains_state(WidgetState::Disabled);
            is_disabled.then_some(disabled)
        });
        let mut table = SliverDataTable::new(columns(), 2, row).style(DataTableThemeData {
            data_row_color: Some(color),
            ..DataTableThemeData::default()
        });
        if let Some(selection) = selection {
            table = table.selection(selection);
        }
        let mut t = mount(table);
        let list = t.frame().draw_list();
        let filled = list.iter().filter(
            |command| matches!(&command.op, DrawOp::Rect { paint, .. } if paint.color == disabled),
        );
        assert_eq!(filled.count(), expected, "{selection:?}");
        assert_eq!(checkboxes(&mut t).len(), expected);
        t.finish();
    }
}

/// The decoration of a table, its own or its theme's, follows the text: in right-to-left text the
/// rule at its start is the one a physical decoration draws on the right.
#[test]
fn a_tables_decoration_follows_the_text() {
    type Decorated = fn(DecorationGeometry) -> BoxedView;
    let rule = Some(BorderSide::new(
        Color::rgb(0, 128, 0),
        4.0,
        BorderStyle::Solid,
    ));
    let start = BoxDecoration::directional().border(BorderDirectional::new(rule, None, None, None));
    let left = BoxDecoration::new().set_border(Some(Border::new(None, None, None, rule)));
    let right = BoxDecoration::new().set_border(Some(Border::new(None, rule, None, None)));
    let tables: [(&str, Decorated); 3] = [
        ("DataTable", |decoration| {
            let table = DataTable::new(columns(), vec![row(0)]);
            table.decoration(decoration).boxed()
        }),
        ("the theme of a DataTable", |decoration| {
            let mut theme = ThemeData::light();
            theme.data_table_theme = Some(DataTableThemeData {
                decoration: Some(decoration),
                ..DataTableThemeData::default()
            });
            Theme::new(theme, DataTable::new(columns(), vec![row(0)])).boxed()
        }),
        ("SliverDataTable", |decoration| {
            let table = SliverDataTable::new(columns(), 1, row).style(DataTableThemeData {
                decoration: Some(decoration),
                ..DataTableThemeData::default()
            });
            CustomScrollView::new((table,)).boxed()
        }),
    ];
    let drawn = |table: Decorated, direction, decoration| -> Vec<String> {
        let view = Directionality::new(direction, table(decoration));
        let mut t = window(boxed_page(ThemeData::light(), view));
        let list = t.frame().draw_list();
        list.iter().map(|command| format!("{command:?}")).collect()
    };
    for (name, table) in tables {
        let mut sides = Vec::new();
        for (direction, physical) in [(TextDirection::Ltr, &left), (TextDirection::Rtl, &right)] {
            let expected = drawn(table, direction, physical.clone().into());
            let logical = drawn(table, direction, start.clone().into());
            assert_eq!(logical, expected, "{name}, {direction:?}");
            let other = if direction.is_ltr() { &right } else { &left };
            sides.push(drawn(table, direction, other.clone().into()) != expected);
        }
        assert_eq!(sides, [true, true], "{name}: the two sides differ");
    }
}
