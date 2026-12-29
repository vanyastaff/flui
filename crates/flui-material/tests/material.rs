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
    ElevatedButton, ElevatedButtonThemeData, Material, MaterialShape, NavigationBar,
    NavigationBarThemeData, NavigationDestination, Theme, ThemeData,
};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ColoredBox, GestureDetector, SizedBox, Text, WidgetStateProperty};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A point near the top-left corner of a 120x40 rect: outside the Stadium's
/// inscribed corner circle (radius = shortest_side/2 = 20, centered at
/// (20, 20); distance from (2, 2) is ≈25.5 > 20) but inside the plain
/// bounding rectangle a sharp-cornered shape would fill.
const CORNER_PROBE: LogicalPoint = LogicalPoint::new(2.0, 2.0);

pub fn stadium_shape_excludes_a_corner_a_sharp_rectangle_would_include() {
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
        .read::<RenderPhysicalModel, Color>(&find::root(), RenderPhysicalModel::color)
        .expect("one Material surface is mounted")
}

/// A `Material` given no color paints the theme's `color_scheme.surface`
/// and repaints with the new surface when the theme changes; one given a
/// color keeps it under any theme.
pub fn a_material_without_a_color_paints_the_theme_surface() {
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

/// The widget's shadow color wins over its component theme's, and that over the M3 default: the
/// theme's `color_scheme.shadow`, or no shadow at all for a bar, a dialog and a drawer.
///
/// Fails against a surface whose shadow is black whatever it is given.
pub fn an_elevated_surface_casts_its_shadow_in_the_color_it_is_given() {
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
        theme.elevated_button_theme = Some(ElevatedButtonThemeData {
            style: Some(ButtonStyle {
                shadow_color: Some(WidgetStateProperty::all(Some(themed))),
                ..ButtonStyle::default()
            }),
        });
        theme
    };

    type Build = fn(Option<Color>) -> BoxedView;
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
    let destinations = || {
        ["Mail", "Chat"]
            .map(|label| NavigationDestination::new(SizedBox::new(24.0, 24.0), label))
            .to_vec()
    };
    // The surface, the shadow it casts by default, and the one of its component theme.
    let cases: [(
        &str,
        Box<dyn Fn(Option<Color>) -> BoxedView>,
        Option<Color>,
        Option<Color>,
    ); 7] = [
        (
            "a surface",
            Box::new(shadowed!(Material::new().elevation(4.0)) as Build),
            Some(scheme),
            Some(scheme),
        ),
        (
            "a card",
            Box::new(shadowed!(Card::new()) as Build),
            Some(scheme),
            Some(themed),
        ),
        (
            "an app bar",
            Box::new(shadowed!(AppBar::new().elevation(4.0)) as Build),
            None,
            Some(themed),
        ),
        (
            "a dialog",
            Box::new(shadowed!(Dialog::new().child(SizedBox::new(40.0, 40.0))) as Build),
            None,
            Some(themed),
        ),
        (
            "a drawer",
            Box::new(shadowed!(Drawer::new()) as Build),
            None,
            None,
        ),
        (
            "a navigation bar",
            Box::new(move |own| shadowed!(NavigationBar::new(destinations()))(own)),
            None,
            Some(themed),
        ),
        (
            "an elevated button",
            Box::new(|own: Option<Color>| {
                let button = ElevatedButton::new(Text::new("Send")).on_pressed(|_ctx| {});
                match own {
                    Some(color) => button
                        .style(ButtonStyle {
                            shadow_color: Some(WidgetStateProperty::all(Some(color))),
                            ..ButtonStyle::default()
                        })
                        .boxed(),
                    None => button.boxed(),
                }
            }),
            Some(scheme),
            Some(themed),
        ),
    ];
    for (name, build, by_default, by_theme) in cases {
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
pub fn a_shadow_follows_the_theme() {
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
