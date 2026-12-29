//! `InputDecorator` mounted in a window: the composed text rows (`RenderParagraph`) it lays out,
//! the label and hint it leaves readable, and the fill and underline it repaints under the pointer
//! (ADR-0423 §5).

use flui_material::{
    InputDecoration, InputDecorationThemeData, InputDecorator, TextField, Theme, ThemeData,
};
use flui_objects::RenderParagraph;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::outline;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::painting::typography::{InlineSpan, TextFill, TextStyle};
use flui_sdk::widgets::{
    SizedBox, TextEditingController, WidgetState, WidgetStateProperty, WidgetStates,
};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

use crate::button_states_at_paint::builds;

/// A small render-object child standing in for a real field's content (e.g.
/// a future `EditableText`) — `SizedBox` renders as `RenderConstrainedBox`,
/// distinct from the decorator's own `RenderDecoratedBox`/`RenderParagraph`
/// nodes, so it can't be confused with them in a render-type count.
fn child_stub() -> SizedBox {
    SizedBox::new(20.0, 20.0)
}

fn decorator_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(300, 150))
}

/// Error replaces helper: with both set, exactly one helper/error text row
/// renders, not two.
pub fn error_replaces_helper_at_the_mounted_level() {
    let theme = ThemeData::light();
    let decoration = InputDecoration {
        helper_text: Some("Helper".to_string()),
        error_text: Some("Error".to_string()),
        filled: true,
        ..Default::default()
    };
    // No label/hint set, so the only text row is the helper-or-error line.
    let mut t = Tester::mount_in(
        Theme::new(theme, InputDecorator::new(decoration).child(child_stub())),
        decorator_window(),
    );

    let text_rows = t.frame().render_all::<RenderParagraph>().len();
    assert_eq!(
        text_rows, 1,
        "error must replace helper, not render alongside it"
    );
    t.finish();
}

/// A standalone decorator keeps its label and hint readable: only a field
/// that publishes them as its own name (as `TextField` does) takes them out of
/// the tree, so a custom field is never left unnamed.
pub fn a_standalone_decorator_keeps_its_label_and_hint_readable() {
    let decoration = InputDecoration {
        label_text: Some("Email".to_string()),
        hint_text: Some("name@example.com".to_string()),
        ..Default::default()
    };
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            InputDecorator::new(decoration)
                .is_empty(true)
                .focused(true)
                .child(child_stub()),
        ),
        decorator_window(),
    );
    for text in ["Email", "name@example.com"] {
        let found = t.try_read(&find::text(text));
        assert!(
            found.is_ok(),
            "{text:?} must stay in the tree:\n{}",
            outline(&t.snapshot().nodes)
        );
    }
    t.finish();
}

const FILL: Color = Color::rgb(230, 230, 240);
const IDLE: Color = Color::rgb(90, 90, 90);
const HOVERED: Color = Color::rgb(0, 0, 200);

/// Inside the field, and outside it.
const ON: LogicalPoint = LogicalPoint::new(24.0, 24.0);
const OFF: LogicalPoint = LogicalPoint::new(500.0, 500.0);

/// A light theme whose fields are filled with `FILL` and underlined with `HOVERED` under the
/// pointer and `IDLE` otherwise.
fn underlined() -> ThemeData {
    let mut theme = ThemeData::light();
    theme.input_decoration_theme = Some(InputDecorationThemeData {
        fill_color: Some(WidgetStateProperty::all(Some(FILL))),
        active_indicator: Some(WidgetStateProperty::resolve_with(
            |states: &WidgetStates| {
                let color = if states.contains_state(WidgetState::Hovered) {
                    HOVERED
                } else {
                    IDLE
                };
                Some(BorderSide::new(color, 1.0, BorderStyle::Solid))
            },
        )),
        ..InputDecorationThemeData::default()
    });
    theme
}

fn filled() -> InputDecoration {
    InputDecoration {
        label_text: Some("Email".to_string()),
        helper_text: Some("Work address".to_string()),
        filled: true,
        ..InputDecoration::default()
    }
}

fn field(theme: ThemeData, decoration: InputDecoration) -> Theme {
    Theme::new(theme, InputDecorator::new(decoration).child(child_stub()))
}

/// The fill and the underline the last presented scene draws.
fn container(t: &mut Tester) -> (Color, Color) {
    let commands = t.frame().draw_list();
    let one = |wanted: fn(&DrawOp) -> Option<Color>| {
        let found: Vec<Color> = commands
            .iter()
            .filter_map(|command| wanted(&command.op))
            .collect();
        assert_eq!(found.len(), 1, "{commands:#?}");
        found[0]
    };
    (
        one(|op| match op {
            DrawOp::RRect { paint, .. } => Some(paint.color),
            _ => None,
        }),
        one(|op| match op {
            DrawOp::DRRect { paint, .. } => Some(paint.color),
            _ => None,
        }),
    )
}

/// The fill of a hovered field: 4% of black over it (`ThemeData.hoverColor`,
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/theme_data.dart:468`).
fn under_the_pointer(fill: Color) -> Color {
    Color::BLACK.with_opacity(0.04).blend_over(fill)
}

/// A pointer over a field repaints its fill and its underline and builds nothing, and so does the
/// pointer that leaves.
///
/// Red-check: leave the hover out of what the listener resolves, and it is not drawn.
/// ```diff
/// src/input_decorator.rs
/// -            self.given.with_state(WidgetState::Hovered)
/// +            self.given
/// ```
/// Red-check: hold a build to be out of date at each change of the states, and the hover builds.
/// ```diff
/// src/painted_control.rs
/// -        built != build
/// +        true || built != build
/// ```
pub fn hovering_a_field_repaints_without_building() {
    let text_field = Theme::new(
        underlined(),
        TextField::new(TextEditingController::new()).decoration(filled()),
    );
    for view in [field(underlined(), filled()), text_field] {
        let mut t = Tester::mount_in(view, decorator_window());
        assert_eq!(container(&mut t), (FILL, IDLE));
        let mouse = HeldPointer::mouse();
        let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
        assert_eq!(container(&mut t), (under_the_pointer(FILL), HOVERED));
        let left = builds(&mut t, |t| mouse.move_to(t, OFF));
        assert_eq!(container(&mut t), (FILL, IDLE));
        assert_eq!((hovered, left), (0, 0));
        t.finish();
    }
}

/// The label of a field in error takes another colour under the pointer
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6037-6058`),
/// which its text is built with, so that hover builds the field.
///
/// Red-check: hold a build to be up to date whatever it composed with, and the label keeps the
/// colour of the field at rest.
/// ```diff
/// src/painted_control.rs
/// -        built != build
/// +        false && built != build
/// ```
pub fn hovering_a_field_in_error_recolours_its_label() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let decoration = InputDecoration {
        error_text: Some("Not an address".to_string()),
        ..filled()
    };
    let mut t = Tester::mount_in(field(theme, decoration), decorator_window());
    let label = |t: &mut Tester| {
        let texts = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
            (
                paragraph.plain_text().to_string(),
                match paragraph
                    .painter()
                    .text()
                    .and_then(InlineSpan::style)
                    .and_then(TextStyle::fill)
                {
                    Some(TextFill::Color(color)) => Some(*color),
                    _ => None,
                },
            )
        });
        texts
            .into_iter()
            .find_map(|(_, (text, color))| (text == "Email").then_some(color))
            .expect("the label's paragraph")
    };
    assert_eq!(label(&mut t), Some(colors.error));
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, ON);
    assert_eq!(label(&mut t), Some(colors.on_error_container));
    mouse.move_to(&mut t, OFF);
    assert_eq!(label(&mut t), Some(colors.error));
    t.finish();
}

/// A field disabled under the pointer shows no hover, and one enabled again shows it at once: the
/// pointer never left.
///
/// Red-check: resolve a disabled field with the controller's hover.
/// ```diff
/// src/input_decorator.rs
/// -            && !self.given.contains_state(WidgetState::Disabled)
/// +            && true
/// ```
pub fn a_field_disabled_under_the_pointer_shows_no_hover() {
    let mut t = Tester::mount_in(field(underlined(), filled()), decorator_window());
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, ON);
    assert_eq!(container(&mut t), (under_the_pointer(FILL), HOVERED));
    t.replace_root(field(
        underlined(),
        InputDecoration {
            enabled: false,
            ..filled()
        },
    ));
    t.pump();
    assert_eq!(container(&mut t), (FILL, IDLE));
    t.replace_root(field(underlined(), filled()));
    t.pump();
    assert_eq!(container(&mut t), (under_the_pointer(FILL), HOVERED));
    t.finish();
}

/// What a build alone changes reaches the container, which keeps its source: a theme of other
/// colours, and one that gives a field no underline.
pub fn a_field_given_another_theme_repaints() {
    let mut t = Tester::mount_in(field(underlined(), filled()), decorator_window());
    assert_eq!(container(&mut t), (FILL, IDLE));
    let themed = |fill, side: Option<BorderSide>| {
        let mut theme = ThemeData::light();
        theme.input_decoration_theme = Some(InputDecorationThemeData {
            fill_color: Some(WidgetStateProperty::all(Some(fill))),
            active_indicator: Some(WidgetStateProperty::all(side)),
            ..InputDecorationThemeData::default()
        });
        field(theme, filled())
    };
    let side = BorderSide::new(HOVERED, 1.0, BorderStyle::Solid);
    t.replace_root(themed(IDLE, Some(side)));
    assert_eq!(container(&mut t), (IDLE, HOVERED));
    t.replace_root(themed(FILL, None));
    let commands = t.frame().draw_list();
    let lines = commands.count(|op| matches!(op, DrawOp::DRRect { .. }));
    let filled =
        commands.count(|op| matches!(op, DrawOp::RRect { paint, .. } if paint.color == FILL));
    assert_eq!((filled, lines), (1, 0));
    t.finish();
}
