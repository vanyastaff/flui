//! `InputDecorator` mounted in a window: the composed text rows (`RenderParagraph`) it lays out,
//! the label and hint it leaves readable, and the fill and underline it repaints under the pointer
//! (ADR-0423 §5).

use flui_material::{
    InputDecoration, InputDecorationThemeData, InputDecorator, TextField, Theme, ThemeData,
};
use flui_objects::RenderParagraph;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::outline;
use flui_sdk::foundation::TextDirection;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::objects::CrossAxisAlignment;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, Column, DefaultTextStyle, Directionality, IntrinsicWidth, SizedBox, Text,
    TextEditingController, WidgetState, WidgetStateProperty, WidgetStates,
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

/// The colours of the text the last presented scene draws, in the order it is drawn.
fn text_colors(t: &mut Tester) -> Vec<Color> {
    let commands = t.frame().draw_list();
    let mut colors = Vec::new();
    for command in &commands {
        if let DrawOp::Paragraph {
            paragraph, fill, ..
        } = &command.op
        {
            colors.extend(
                paragraph
                    .runs()
                    .map(|run| run.fill().unwrap_or(fill).color().expect("one colour")),
            );
        }
    }
    colors
}

/// The label of a field in error takes another colour under the pointer
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6037-6058`),
/// which it reads at paint, so that hover builds nothing. The line below keeps its own.
///
/// Red-check: the label's style keeps the colour, and the hover builds the field.
/// ```diff
/// src/input_decorator.rs
/// -                Some(_) => label.map(|style| style.with_fill(None)),
/// +                Some(_) => label,
/// ```
/// Red-check: the record holds no colour of the label.
/// ```diff
/// src/input_decorator.rs
/// -            (container, label_color.unwrap_or(Color::TRANSPARENT)),
/// +            (container, Color::TRANSPARENT),
/// ```
pub fn hovering_a_field_in_error_repaints_its_label_without_building() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let decoration = InputDecoration {
        error_text: Some("Not an address".to_string()),
        ..filled()
    };
    let mut t = Tester::mount_in(field(theme, decoration), decorator_window());
    assert_eq!(text_colors(&mut t), [colors.error, colors.error]);
    let mouse = HeldPointer::mouse();
    let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
    assert_eq!(
        text_colors(&mut t),
        [colors.on_error_container, colors.error]
    );
    let left = builds(&mut t, |t| mouse.move_to(t, OFF));
    assert_eq!(text_colors(&mut t), [colors.error, colors.error]);
    assert_eq!((hovered, left), (0, 0));
    t.finish();
}

/// A label's style that names a colour alone keeps the size of the text around the field, and one
/// that names none keeps its colour too. A style that differs under the pointer in more than its
/// colour is the new one at once.
///
/// Red-check: the label stands in a scope of its own style alone.
/// ```diff
/// src/input_decorator.rs
/// -                DefaultTextStyle::merge(ctx, &label_style, Text::new(label_text))
/// +                DefaultTextStyle::new(label_style, Text::new(label_text))
/// ```
/// Red-check: a build is held to be up to date whatever it composed with.
/// ```diff
/// src/painted_control.rs
/// -        built != build
/// +        false && built != build
/// ```
pub fn a_label_keeps_the_text_style_around_its_field() {
    const AROUND: f64 = 30.0;
    const LARGE: f64 = 40.0;
    let mounted = |label: fn(bool) -> TextStyle| {
        let mut theme = ThemeData::light();
        theme.input_decoration_theme = Some(InputDecorationThemeData {
            label_style: Some(WidgetStateProperty::resolve_with(
                move |states: &WidgetStates| {
                    Some(label(states.contains_state(WidgetState::Hovered)))
                },
            )),
            ..InputDecorationThemeData::default()
        });
        let decoration = InputDecoration {
            helper_text: None,
            ..filled()
        };
        let around = TextStyle::new().with_font_size(AROUND).with_color(IDLE);
        let field = InputDecorator::new(decoration)
            .is_empty(true)
            .child(child_stub());
        Tester::mount_in(
            Theme::new(theme, DefaultTextStyle::new(around, field)),
            decorator_window(),
        )
    };
    let mut plain = mounted(|_| TextStyle::new());
    assert_eq!(text_colors(&mut plain), [IDLE]);
    let around = label_height(&mut plain);
    plain.finish();

    let mut coloured = mounted(|_| TextStyle::new().with_color(HOVERED));
    assert_eq!(text_colors(&mut coloured), [HOVERED]);
    assert_eq!(label_height(&mut coloured), around);
    coloured.finish();

    let mut grown = mounted(|hovered| {
        let style = TextStyle::new().with_color(HOVERED);
        if hovered {
            style.with_font_size(LARGE)
        } else {
            style
        }
    });
    assert_eq!(label_height(&mut grown), around);
    HeldPointer::mouse().move_to(&mut grown, ON);
    assert!(
        label_height(&mut grown) > around,
        "the larger label is laid out"
    );
    grown.finish();
}

/// A field of the label's colour alone. A root that makes an equal one again does not build it.
#[derive(Clone, PartialEq, StatelessView)]
struct KeptField;

impl StatelessView for KeptField {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let decoration = InputDecoration {
            helper_text: None,
            ..filled()
        };
        InputDecorator::new(decoration).child(child_stub())
    }
}

/// A label follows the text style around its field when that changes and nothing else builds the
/// field.
///
/// Red-check: the label stands in a scope of its own style alone.
/// ```diff
/// src/input_decorator.rs
/// -                DefaultTextStyle::merge(ctx, &label_style, Text::new(label_text))
/// +                DefaultTextStyle::new(label_style, Text::new(label_text))
/// ```
pub fn a_label_follows_a_new_text_style_around_its_field() {
    let mut theme = ThemeData::light();
    theme.input_decoration_theme = Some(InputDecorationThemeData {
        label_style: Some(WidgetStateProperty::all(Some(
            TextStyle::new().with_color(HOVERED),
        ))),
        ..InputDecorationThemeData::default()
    });
    let around = |size: f64| {
        let style = TextStyle::new().with_font_size(size);
        Theme::new(theme.clone(), DefaultTextStyle::new(style, KeptField))
    };
    let mut t = Tester::mount_in(around(20.0), decorator_window());
    let small = label_height(&mut t);
    t.replace_root(around(40.0));
    assert!(label_height(&mut t) > small, "the larger style reaches it");
    assert_eq!(text_colors(&mut t), [HOVERED]);
    t.finish();
}

/// The height of the tallest text of the frame, the label at the size it is shown.
fn label_height(t: &mut Tester) -> f64 {
    let texts = t.frame().render_all::<RenderParagraph>();
    let heights = texts
        .iter()
        .map(|text| text.size.expect("the text is laid out").height);
    heights.fold(0.0, f64::max)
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

/// A labelled field is 56 px, whether its label rests on the input's line or floats above it, and
/// 40 px without a label. The hint lies on the input's line, so that it changes no height, and the
/// text under it is where it was.
pub fn a_labelled_field_keeps_its_height_as_its_label_floats() {
    const INPUT: f64 = 24.0;
    let field = |labelled: bool, hinted: bool, focused: bool, is_empty: bool| {
        let decoration = InputDecoration {
            label_text: labelled.then(|| "Email".to_string()),
            hint_text: hinted.then(|| "name@example.com, or any name you like. ".repeat(3)),
            filled: true,
            ..InputDecoration::default()
        };
        let input = SizedBox::new(100.0, INPUT).child(Text::new("Input"));
        Theme::new(
            ThemeData::light(),
            Column::new((InputDecorator::new(decoration)
                .focused(focused)
                .is_empty(is_empty)
                .child(input),))
            .cross_axis_alignment(CrossAxisAlignment::Stretch),
        )
    };
    let mut t = Tester::mount_in(field(true, true, false, true), decorator_window());
    let mut measure = |labelled, hinted, focused, is_empty| {
        t.replace_root(field(labelled, hinted, focused, is_empty));
        t.pump();
        let commands = t
            .frame()
            .draw_commands(&find::root())
            .expect("the field paints");
        let height = commands.iter().find_map(|command| match &command.op {
            DrawOp::RRect { rrect, .. } => Some(command.payload(*rrect).rect.height()),
            _ => None,
        });
        let height = height.expect("the container is filled");
        let input = t.rect(&find::text("Input")).y;
        let label = labelled.then(|| {
            let label = t.rect(&find::text("Email"));
            (label.y, label.height)
        });
        (height, input, label)
    };
    let at_rest = measure(true, true, false, true);
    assert_eq!(at_rest, (56.0, 24.0, Some((16.0, 24.0))), "in the middle");
    let floats = (56.0, 24.0, Some((8.0, 16.0)));
    assert_eq!(
        measure(true, true, true, true),
        floats,
        "focused, with its hint"
    );
    assert_eq!(
        measure(true, true, true, false),
        floats,
        "focused and filled"
    );
    assert_eq!(measure(true, false, false, false), floats, "filled");
    assert_eq!(
        measure(false, true, false, true),
        (40.0, 8.0, None),
        "no label"
    );
    t.finish();
}

/// In right-to-left text the hint, the floating label and the label at rest begin at the right
/// padding, and a label at rest counts for the width a field asks for.
pub fn a_hint_and_a_label_stand_on_the_reading_side() {
    let field = |focused| {
        let decoration = InputDecoration {
            label_text: Some("Email".to_string()),
            hint_text: Some("name".to_string()),
            ..InputDecoration::default()
        };
        let decorator = InputDecorator::new(decoration)
            .focused(focused)
            .is_empty(true)
            .child(SizedBox::new(4.0, 24.0));
        Theme::new(
            ThemeData::light(),
            Directionality::new(
                TextDirection::Rtl,
                Column::new((decorator,)).cross_axis_alignment(CrossAxisAlignment::Stretch),
            ),
        )
    };
    let mut t = Tester::mount_in(field(false), decorator_window());
    let right = |t: &mut Tester, text: &str| {
        let rect = t.rect(&find::text(text));
        rect.x + rect.width
    };
    assert_eq!(right(&mut t, "Email"), 288.0, "at rest");
    t.replace_root(field(true));
    t.pump();
    assert_eq!(right(&mut t, "Email"), 288.0, "floating");
    assert_eq!(right(&mut t, "name"), 288.0);
    t.finish();

    let decoration = InputDecoration {
        label_text: Some("Email".to_string()),
        ..InputDecoration::default()
    };
    let decorator = InputDecorator::new(decoration)
        .is_empty(true)
        .child(SizedBox::new(4.0, 24.0));
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Center::new().child(IntrinsicWidth::new().child(decorator)),
        ),
        decorator_window(),
    );
    assert!(t.rect(&find::text("Email")).width > 20.0, "the whole label");
    t.finish();
}
