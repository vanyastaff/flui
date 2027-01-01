//! `ElevatedButton` mounted in a window: the widget-level style over the theme's, the button
//! node a screen reader reads, and the identifier every Material control publishes.
//!
//! `ElevatedButton` stands in for the whole `ButtonStyleButtonCore`
//! composition here; `FilledButton`/`OutlinedButton`/`TextButton` share the
//! identical composition path (only their `default_style` tables differ,
//! covered by each file's own unit tests), so one button's worth of
//! integration coverage is enough to prove the wiring, not four.

use std::rc::Rc;

use flui_material::{
    ButtonStyle, ElevatedButton, ElevatedButtonThemeData, FilledButton, IconButton, OutlinedButton,
    TextButton, Theme, ThemeData,
};
use flui_objects::RenderPhysicalModel;
use flui_protocol::tree::outline;
use flui_protocol::wire::{ActionName, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::TextDirection;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{Alignment, AlignmentDirectional, AlignmentGeometry, DrawOp};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Directionality, Text, WidgetStateProperty};
use flui_testing::scenario::tree::{children_of, nodes_below_window};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window a button fills: 120 by 48.
fn button_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(120, 48))
}

/// The highest tier still wins over a configured theme: an explicit
/// `.style(..)` override on the widget itself must resolve over the theme's
/// `elevated_button_theme` (`widget_style ?? theme_style ?? default`), read as the colour of the
/// Material surface the button composes.
#[test]
fn widget_level_style_wins_over_the_elevated_button_theme() {
    let themed_background = Color::rgb(1, 1, 1);
    let widget_background = Color::rgb(9, 9, 9);
    let mut theme = ThemeData::light();
    theme.elevated_button_theme = Some(ElevatedButtonThemeData {
        style: Some(ButtonStyle {
            background_color: Some(WidgetStateProperty::all(Some(themed_background))),
            ..Default::default()
        }),
    });

    let mut t = Tester::mount_in(
        Theme::new(
            theme,
            ElevatedButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .style(ButtonStyle {
                    background_color: Some(WidgetStateProperty::all(Some(widget_background))),
                    ..Default::default()
                }),
        ),
        button_window(),
    );

    let color = t
        .frame()
        .read::<Mounted<RenderPhysicalModel>, Color>(&find::root(), |surface| {
            surface.configuration().color()
        })
        .expect("ElevatedButton must compose one Material surface");
    assert_eq!(
        color, widget_background,
        "an explicit widget-level style must win over a configured elevated_button_theme",
    );
    t.finish();
}

/// A button rebuilt under another theme takes that theme's defaults: the
/// default style the button keeps between builds follows the theme it was
/// computed from, read as the colour of the Material surface it composes.
#[test]
fn a_button_rebuilt_under_another_theme_takes_its_defaults() {
    let themed = |surface: Color| {
        let mut theme = ThemeData::light();
        theme.color_scheme.surface_container_low = surface;
        theme
    };
    let button = || ElevatedButton::new(Text::new("Save")).on_pressed(|_ctx| {});
    let surface = |t: &mut Tester<_>| {
        t.frame()
            .read::<Mounted<RenderPhysicalModel>, Color>(&find::root(), |surface| {
                surface.configuration().color()
            })
            .expect("ElevatedButton must compose one Material surface")
    };
    let (first, second) = (Color::rgba(1, 2, 3, 255), Color::rgba(4, 5, 6, 255));

    let mut t = Tester::mount_in(Theme::new(themed(first), button()), button_window());
    assert_eq!(surface(&mut t), first, "the first theme's default surface");
    t.replace_root(Theme::new(themed(second), button()));
    t.pump();
    assert_eq!(
        surface(&mut t),
        second,
        "the button rebuilt under another theme takes that theme's default surface"
    );
    t.finish();
}

/// A `FilledButton` turned tonal under the same theme data takes the tonal
/// table's defaults: the theme is the same `Rc`, so only the table tells the
/// two default styles apart.
#[test]
fn a_filled_button_turned_tonal_under_one_theme_takes_the_tonal_defaults() {
    let mut theme = ThemeData::light();
    let (filled, tonal) = (Color::rgba(1, 2, 3, 255), Color::rgba(4, 5, 6, 255));
    theme.color_scheme.primary = filled;
    theme.color_scheme.secondary_container = tonal;
    let theme = Rc::new(theme);
    let surface = |t: &mut Tester<_>| {
        t.frame()
            .read::<Mounted<RenderPhysicalModel>, Color>(&find::root(), |surface| {
                surface.configuration().color()
            })
            .expect("FilledButton must compose one Material surface")
    };

    let mut t = Tester::mount_in(
        Theme::new(
            Rc::clone(&theme),
            FilledButton::new(Text::new("Save")).on_pressed(|_ctx| {}),
        ),
        button_window(),
    );
    assert_eq!(surface(&mut t), filled, "the filled table's surface");
    t.replace_root(Theme::new(
        Rc::clone(&theme),
        FilledButton::tonal(Text::new("Save")).on_pressed(|_ctx| {}),
    ));
    t.pump();
    assert_eq!(
        surface(&mut t),
        tonal,
        "the same theme with the tonal table gives the tonal surface"
    );
    t.finish();
}

// ===========================================================================
// Accessibility semantics: the button node on the well
// ===========================================================================
//
// Flutter wraps a `ButtonStyleButton` in `Semantics(container: true, button:
// true, enabled: ..)`. Here the well's interactive node carries that
// description (`crates/flui-material/src/button_style_button.rs`), so the
// child `Text`'s label merges into it and the button is one node with the
// role, the enabled state, the click and the focus a screen reader acts on.
// `ElevatedButton` stands in for the whole `ButtonStyleButtonCore` family
// here (see this file's own module doc): `FilledButton`, `OutlinedButton`,
// `TextButton` and `IconButton` share the composition.

/// One button, one label: the child `Text`'s `RenderParagraph` label merges
/// into the button node `ButtonStyleButtonCore` describes on its well,
/// rather than forming a second, separate node.
#[test]
fn elevated_button_with_text_child_announces_one_labelled_button_node() {
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            ElevatedButton::new(Text::new("Increment")).on_pressed(|_ctx| {}),
        ),
        button_window(),
    );
    let node = t.read(&find::text("Increment"));
    let tree = t.snapshot();
    let shown = outline(&tree.nodes);

    assert_eq!(node.role, Role::Button, "Tree was:\n{shown}");
    assert!(
        !node.disabled,
        "an ElevatedButton with on_pressed set must announce enabled. Tree was:\n{shown}",
    );
    assert!(
        children_of(&tree, node.id).is_some_and(|below| below.is_empty()),
        "the child paragraph's label must merge into the button's own node, not form a \
         separate child node. Tree was:\n{shown}",
    );
    t.finish();
}

/// The button is one node whatever its state: enabled, it offers the click
/// and the focus a screen reader acts on; disabled, it says so and offers
/// no click. Either way it covers the button's box and has no child node.
#[test]
fn style_button_is_one_button_node_enabled_or_disabled() {
    for enabled in [true, false] {
        let name = if enabled { "enabled" } else { "disabled" };
        let mut button = ElevatedButton::new(Text::new("Save"));
        if enabled {
            button = button.on_pressed(|_ctx| {});
        }
        let mut t = Tester::mount_in(Theme::new(ThemeData::light(), button), button_window());
        let save = find::text("Save");
        let node = t.read(&save);
        let tree = t.snapshot();
        let shown = outline(&tree.nodes);
        assert_eq!(node.role, Role::Button, "{name}:\n{shown}");
        assert_eq!(node.disabled, !enabled, "{name}:\n{shown}");
        assert_eq!(
            node.actions.contains(&ActionName::Invoke),
            enabled,
            "{name}:\n{shown}"
        );
        if enabled {
            assert!(
                node.actions.contains(&ActionName::Focus),
                "{name}:\n{shown}"
            );
        }
        assert!(
            children_of(&tree, node.id).is_some_and(|below| below.is_empty()),
            "{name}:\n{shown}"
        );
        let bounds = t.rect(&save);
        assert_eq!(
            (bounds.width, bounds.height),
            (120.0, 48.0),
            "{name}:\n{shown}"
        );
        t.finish();
    }
}

/// Every Material control that builds its own semantics publishes the identifier its author gave
/// it (ADR-0240) as the identifier of the node it forms or joins, under the role it announces,
/// and never in what it announces. A control without a label of its own is named as an
/// application names it, since the end's audit refuses an unnamed control: a toggle by a
/// `Semantics` label around it, whose node the toggle joins and keeps its identifier on
/// (ADR-0407 §3), and the icon button by its icon's label.
#[test]
fn material_controls_publish_their_identifier() {
    use flui_material::{
        Checkbox, Chip, FilledButton, FilterChip, IconButton, InputDecoration, OutlinedButton,
        Radio, Switch, TextButton, TextField,
    };
    use flui_sdk::view::prelude::*;
    use flui_sdk::widgets::{Icon, Semantics, TextEditingController};

    /// An identifier, the role its node announces, and the control.
    type Row = (&'static str, Role, fn() -> BoxedView);
    let rows: [Row; 11] = [
        ("elevated", Role::Button, || {
            ElevatedButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .identifier("elevated")
                .boxed()
        }),
        ("filled", Role::Button, || {
            FilledButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .identifier("filled")
                .boxed()
        }),
        ("outlined", Role::Button, || {
            OutlinedButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .identifier("outlined")
                .boxed()
        }),
        ("text", Role::Button, || {
            TextButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .identifier("text")
                .boxed()
        }),
        ("icon", Role::Button, || {
            IconButton::new(Icon::none().size(24.0).semantic_label("Open"))
                .on_pressed(|_ctx| {})
                .identifier("icon")
                .boxed()
        }),
        ("checkbox", Role::CheckBox, || {
            Semantics::new()
                .label("Accept")
                .child(
                    Checkbox::new(false)
                        .on_changed(|_ctx, _value| {})
                        .identifier("checkbox"),
                )
                .boxed()
        }),
        ("switch", Role::Switch, || {
            Semantics::new()
                .label("Wi-Fi")
                .child(
                    Switch::new(false)
                        .on_changed(|_ctx, _value| {})
                        .identifier("switch"),
                )
                .boxed()
        }),
        ("radio", Role::RadioButton, || {
            Semantics::new()
                .label("Season")
                .child(
                    Radio::new("spring", Some("spring"))
                        .on_changed(|_ctx, _value| {})
                        .identifier("radio"),
                )
                .boxed()
        }),
        ("chip", Role::Button, || {
            Chip::new(Text::new("Tag"))
                .on_pressed(|_ctx| {})
                .identifier("chip")
                .boxed()
        }),
        ("filter-chip", Role::Button, || {
            FilterChip::new(Text::new("Tag"))
                .on_selected(|_ctx, _selected| {})
                .identifier("filter-chip")
                .boxed()
        }),
        ("field", Role::TextInput, || {
            TextField::new(TextEditingController::new())
                .decoration(InputDecoration {
                    label_text: Some("Name".to_owned()),
                    ..InputDecoration::default()
                })
                .identifier("field")
                .boxed()
        }),
    ];

    let mut failed = Vec::new();
    for (identifier, role, view) in rows {
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), view()),
            TestWindow::new(WindowSpec::new(200, 80)),
        );
        let tree = t.snapshot();
        let carriers: Vec<_> = nodes_below_window(&tree)
            .into_iter()
            .filter(|node| node.identifier.as_deref() == Some(identifier))
            .collect();
        let [node] = carriers.as_slice() else {
            failed.push(format!(
                "{identifier}: {} nodes carry it\n{}",
                carriers.len(),
                outline(&tree.nodes)
            ));
            t.finish();
            continue;
        };
        if node.role != role {
            failed.push(format!("{identifier}: on a {:?} node", node.role));
        }
        let announced = [&node.name, &node.value, &node.description];
        if announced
            .iter()
            .copied()
            .flatten()
            .any(|text| text.contains(identifier))
        {
            failed.push(format!("{identifier}: announced in {announced:?}"));
        }
        t.finish();
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A button wider and taller than its label holds it at its centre, whichever kind of button it is, and
/// where the style says otherwise there: the button's own style first, then the theme's.
#[test]
fn a_label_sits_at_the_centre_of_a_larger_button_or_where_the_style_says() {
    /// Where the painted label's centre is from the centre of the window, which the button fills.
    fn offset(button: impl IntoView, theme: ThemeData) -> (f64, f64) {
        let mut t = Tester::mount_in(Theme::new(theme, button), button_window());
        let commands = t.frame().draw_commands(&find::root()).expect("painted");
        let drawn = commands.iter().find_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, offset, ..
            } if paragraph.text() == "Save" => {
                let (x, y) = command.transform.transform_point(offset.dx, offset.dy);
                let size = paragraph.size();
                Some((x + size.width / 2.0 - 60.0, y + size.height / 2.0 - 24.0))
            }
            _ => None,
        });
        t.finish();
        drawn.expect("the label is painted")
    }
    let label = || Text::new("Save");
    let style = |alignment: AlignmentGeometry| ButtonStyle {
        alignment: Some(alignment),
        ..Default::default()
    };
    let light = ThemeData::light;
    for (kind, (x, y)) in [
        (
            "elevated",
            offset(ElevatedButton::new(label()).on_pressed(|_ctx| {}), light()),
        ),
        (
            "filled",
            offset(FilledButton::new(label()).on_pressed(|_ctx| {}), light()),
        ),
        (
            "outlined",
            offset(OutlinedButton::new(label()).on_pressed(|_ctx| {}), light()),
        ),
        (
            "text",
            offset(TextButton::new(label()).on_pressed(|_ctx| {}), light()),
        ),
        (
            "icon",
            offset(IconButton::new(label()).on_pressed(|_ctx| {}), light()),
        ),
    ] {
        assert!(x.abs() < 0.5 && y.abs() < 0.5, "{kind}: {x}, {y}");
    }
    let mut themed = light();
    themed.elevated_button_theme = Some(ElevatedButtonThemeData {
        style: Some(style(Alignment::CENTER_RIGHT.into())),
    });
    let button = || ElevatedButton::new(label()).on_pressed(|_ctx| {});
    let (x, y) = offset(button(), themed.clone());
    assert!(x > 1.0 && y.abs() < 0.5, "the theme's right: {x}, {y}");
    let (x, y) = offset(button().style(style(Alignment::TOP_LEFT.into())), themed);
    assert!(x < -1.0 && y < -1.0, "the button's own corner: {x}, {y}");
    let start = || button().style(style(AlignmentDirectional::CENTER_START.into()));
    let (x, _) = offset(start(), light());
    assert!(x < -1.0, "the start, left to right: {x}");
    let (x, _) = offset(Directionality::new(TextDirection::Rtl, start()), light());
    assert!(x > 1.0, "the start, right to left: {x}");
}

/// A control whose label is one text with a widget among its words is named by the words, as one
/// whose label is a text alone: by its contents, where the text stays a node below it, or by what
/// it merges.
#[test]
fn a_control_is_named_by_the_words_beside_a_widget_in_its_label() {
    use flui_material::{DefaultTabController, Material, Switch, Tab, TabBar};
    use flui_sdk::view::{BoxedView, ViewExt};
    use flui_sdk::widgets::{InlineContentBuilder, MergeSemantics, Row, SizedBox};
    let label = || {
        let mut words = InlineContentBuilder::new();
        words.widget(SizedBox::new(12.0, 12.0)).text(" Save");
        Text::rich(words.build())
    };
    let tabs = vec![Tab::child(label()), Tab::text("Two")];
    let switch = Switch::new(true).on_changed(|_ctx, _is_on| {});
    let cases: [(Role, BoxedView); 3] = [
        (
            Role::Button,
            ElevatedButton::new(label()).on_pressed(|_ctx| {}).boxed(),
        ),
        (
            Role::Tab,
            DefaultTabController::new(2, TabBar::secondary(tabs)).boxed(),
        ),
        (
            Role::Switch,
            MergeSemantics::new()
                .child(Row::new((switch, label())))
                .boxed(),
        ),
    ];
    for (role, control) in cases {
        let app = Theme::new(ThemeData::light(), Material::new().child(control));
        let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(300, 100)));
        let tree = t.snapshot();
        let shown = outline(&tree.nodes);
        let nodes = nodes_below_window(&tree);
        let node = nodes.into_iter().find(|node| node.role == role);
        let node = node.unwrap_or_else(|| panic!("no {role:?}:\n{shown}"));
        assert_eq!(node.name.as_deref(), Some(" Save"), "{shown}");
        t.finish();
    }
}
