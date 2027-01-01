//! `Material` mounted in a window: its shape reaches paint and hit test.
//!
//! `RenderPhysicalClip::hit_test` tests the clip shape before the child
//! (`crates/flui-objects/src/proxy/physical_model.rs`), so a point in a corner of a mounted
//! `Material` tells whether the configured shape, and not the default one, reached the render
//! object.

use std::cell::Cell;
use std::rc::Rc;

use flui_material::{
    AppBar, AppBarThemeData, ButtonStyle, Card, CardThemeData, Dialog, DialogThemeData, Drawer,
    ElevatedButton, ElevatedButtonThemeData, FilledButton, FilledButtonThemeData, IconButton,
    IconButtonThemeData, Material, MaterialShape, NavigationBar, NavigationBarThemeData,
    NavigationDestination, OutlinedButton, OutlinedButtonThemeData, SliverAppBar, TextButton,
    TextButtonThemeData, Theme, ThemeData,
};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    ColoredBox, CustomScrollView, GestureDetector, Icon, IconData, SizedBox, Text,
    WidgetStateProperty,
};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A point near the top-left corner of a 120x40 rect: outside the Stadium's
/// inscribed corner circle (radius = shortest_side/2 = 20, centered at
/// (20, 20); distance from (2, 2) is ≈25.5 > 20) but inside the plain
/// bounding rectangle a sharp-cornered shape would fill.
const CORNER_PROBE: LogicalPoint = LogicalPoint::new(2.0, 2.0);

#[test]
fn stadium_shape_excludes_a_corner_a_sharp_rectangle_would_include() {
    let taps = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&taps);
    let mut t = Tester::mount_in(
        Material::new()
            .color(Color::WHITE)
            .shape(MaterialShape::Stadium)
            .child(
                GestureDetector::new()
                    .on_tap(move |_ctx| counted.set(counted.get() + 1))
                    .child(ColoredBox::new(Color::rgb(200, 10, 10))),
            ),
        TestWindow::new(WindowSpec::new(120, 40)),
    );

    t.perform(&tap_at(CORNER_PROBE));

    assert_eq!(
        taps.get(),
        0,
        "Material's Stadium clip must exclude this corner point from hit-testing, \
         so the wrapped GestureDetector never sees the tap"
    );
    t.finish();
}

/// The fill color the one mounted `Material` paints.
fn painted_color(t: &mut Tester) -> Color {
    t.frame()
        .read::<Mounted<RenderPhysicalModel>, Color>(&find::root(), |surface| {
            surface.configuration().color()
        })
        .expect("one Material surface is mounted")
}

/// A `Material` given no color paints the theme's `color_scheme.surface`
/// and repaints with the new surface when the theme changes; one given a
/// color keeps it under any theme.
#[test]
fn a_material_without_a_color_paints_the_theme_surface() {
    let recolored = {
        let mut theme = ThemeData::light();
        theme.color_scheme.surface = Color::rgb(12, 34, 56);
        theme
    };
    let surface = || Material::new().child(SizedBox::new(10.0, 10.0));
    let window = || TestWindow::new(WindowSpec::new(40, 40));

    let mut t = Tester::mount_in(Theme::new(ThemeData::light(), surface()), window());
    assert_eq!(
        painted_color(&mut t),
        ThemeData::light().color_scheme.surface
    );

    t.replace_root(Theme::new(recolored.clone(), surface()));
    assert_eq!(painted_color(&mut t), Color::rgb(12, 34, 56));

    t.replace_root(Theme::new(ThemeData::dark(), surface()));
    assert_eq!(
        painted_color(&mut t),
        ThemeData::dark().color_scheme.surface
    );
    t.finish();

    let own = Color::rgb(200, 10, 10);
    let mut t = Tester::mount_in(
        Theme::new(ThemeData::light(), surface().color(own)),
        window(),
    );
    assert_eq!(painted_color(&mut t), own);
    t.replace_root(Theme::new(recolored, surface().color(own)));
    assert_eq!(painted_color(&mut t), own);
    t.finish();

    // No `Theme` above: the light baseline, as Flutter's `ThemeData.fallback()`.
    let mut t = Tester::mount_in(surface(), window());
    assert_eq!(
        painted_color(&mut t),
        ThemeData::light().color_scheme.surface
    );
    t.finish();
}

/// The colors of the shadows the last frame draws, in paint order.
fn shadow_colors(t: &mut Tester) -> Vec<Color> {
    let commands = t.frame().draw_list();
    let shadow = |op: &DrawOp| match op {
        DrawOp::Shadow { color, .. } => Some(*color),
        _ => None,
    };
    commands
        .iter()
        .filter_map(|command| shadow(&command.op))
        .collect()
}

/// A surface over the page: its name, the view of it with the shadow color it is given, and the
/// color of the shadow it casts when given none, first by default and then by its component theme.
type Raised = (
    &'static str,
    fn(Option<Color>) -> BoxedView,
    [Option<Color>; 2],
);

/// The widget's shadow color wins over its component theme's, and that over the M3 default: the
/// theme's `color_scheme.shadow`, or no shadow at all for a bar, a dialog, a drawer and a button
/// without a fill of its own.
///
/// Fails against a surface whose shadow is black whatever it is given.
#[test]
fn an_elevated_surface_casts_its_shadow_in_the_color_it_is_given() {
    let (scheme, themed, own) = (Color::RED, Color::GREEN, Color::BLUE);
    let plain = {
        let mut theme = ThemeData::light();
        theme.color_scheme.shadow = scheme;
        theme
    };
    let component = {
        let mut theme = plain.clone();
        theme.app_bar_theme = Some(AppBarThemeData {
            shadow_color: Some(themed),
            ..AppBarThemeData::default()
        });
        theme.card_theme = Some(CardThemeData {
            shadow_color: Some(themed),
            ..CardThemeData::default()
        });
        theme.dialog_theme = Some(DialogThemeData {
            shadow_color: Some(themed),
            ..DialogThemeData::default()
        });
        theme.navigation_bar_theme = Some(NavigationBarThemeData {
            shadow_color: Some(themed),
            ..NavigationBarThemeData::default()
        });
        let style = || {
            Some(ButtonStyle {
                shadow_color: Some(WidgetStateProperty::all(Some(themed))),
                ..ButtonStyle::default()
            })
        };
        theme.elevated_button_theme = Some(ElevatedButtonThemeData { style: style() });
        theme.filled_button_theme = Some(FilledButtonThemeData { style: style() });
        theme.outlined_button_theme = Some(OutlinedButtonThemeData { style: style() });
        theme.text_button_theme = Some(TextButtonThemeData { style: style() });
        theme.icon_button_theme = Some(IconButtonThemeData { style: style() });
        theme
    };

    /// `$view` with the shadow color, where there is one.
    macro_rules! shadowed {
        ($view:expr) => {
            |own| {
                let view = $view;
                match own {
                    Some(color) => view.shadow_color(color).boxed(),
                    None => view.boxed(),
                }
            }
        };
    }
    /// `$button`, raised by its style and given the shadow color, where there is one.
    macro_rules! raised {
        ($button:expr) => {
            |own: Option<Color>| {
                let style = ButtonStyle {
                    elevation: Some(WidgetStateProperty::all(Some(4.0))),
                    shadow_color: own.map(|color| WidgetStateProperty::all(Some(color))),
                    ..ButtonStyle::default()
                };
                $button.on_pressed(|_ctx| {}).style(style).boxed()
            }
        };
    }
    let cases: [Raised; 13] = [
        (
            "a surface",
            shadowed!(Material::new().elevation(4.0)),
            [Some(scheme), Some(scheme)],
        ),
        (
            "a card",
            shadowed!(Card::new()),
            [Some(scheme), Some(themed)],
        ),
        (
            "an app bar",
            shadowed!(AppBar::new().elevation(4.0)),
            [None, Some(themed)],
        ),
        (
            "a sliver app bar",
            |own| {
                let bar = SliverAppBar::new().elevation(4.0);
                let bar = match own {
                    Some(color) => bar.shadow_color(color),
                    None => bar,
                };
                CustomScrollView::new((bar,)).boxed()
            },
            [None, Some(themed)],
        ),
        (
            "a dialog",
            shadowed!(Dialog::new().child(SizedBox::new(40.0, 40.0))),
            [None, Some(themed)],
        ),
        ("a drawer", shadowed!(Drawer::new()), [None, None]),
        (
            "a navigation bar",
            shadowed!(NavigationBar::new(
                ["Mail", "Chat"]
                    .map(|label| NavigationDestination::new(SizedBox::new(24.0, 24.0), label))
                    .to_vec()
            )),
            [None, Some(themed)],
        ),
        (
            "an elevated button",
            raised!(ElevatedButton::new(Text::new("Send"))),
            [Some(scheme), Some(themed)],
        ),
        (
            "a filled button",
            raised!(FilledButton::new(Text::new("Send"))),
            [Some(scheme), Some(themed)],
        ),
        (
            "a tonal button",
            raised!(FilledButton::tonal(Text::new("Send"))),
            [Some(scheme), Some(themed)],
        ),
        (
            "an outlined button",
            raised!(OutlinedButton::new(Text::new("Send"))),
            [None, Some(themed)],
        ),
        (
            "a text button",
            raised!(TextButton::new(Text::new("Send"))),
            [None, Some(themed)],
        ),
        (
            "an icon button",
            raised!(IconButton::new(
                Icon::new(IconData::new(0x41)).semantic_label("Star")
            )),
            [None, Some(themed)],
        ),
    ];
    for (name, build, [by_default, by_theme]) in cases {
        let show = |theme: &ThemeData, own| {
            let mut t = Tester::mount_in(
                Theme::new(theme.clone(), build(own)),
                TestWindow::new(WindowSpec::new(600, 400)),
            );
            let colors = shadow_colors(&mut t);
            t.finish();
            colors
        };
        let expected = |color: Option<Color>| Vec::from_iter(color);
        assert_eq!(
            show(&plain, None),
            expected(by_default),
            "{name}, by default"
        );
        assert_eq!(
            show(&component, None),
            expected(by_theme),
            "{name}, by its theme"
        );
        assert_eq!(show(&component, Some(own)), [own], "{name}, by its own");
        assert_eq!(
            show(&component, Some(Color::TRANSPARENT)),
            [],
            "{name}, without one"
        );
    }
}

/// A shadow in the theme's color follows a change of the theme.
#[test]
fn a_shadow_follows_the_theme() {
    let theme = |shadow| {
        let mut theme = ThemeData::light();
        theme.color_scheme.shadow = shadow;
        theme
    };
    let surface = || Material::new().color(Color::WHITE).elevation(2.0);
    let window = TestWindow::new(WindowSpec::new(40, 40));
    let mut t = Tester::mount_in(Theme::new(theme(Color::RED), surface()), window);
    assert_eq!(shadow_colors(&mut t), [Color::RED]);
    t.replace_root(Theme::new(theme(Color::BLUE), surface()));
    assert_eq!(shadow_colors(&mut t), [Color::BLUE]);
    t.finish();
}
