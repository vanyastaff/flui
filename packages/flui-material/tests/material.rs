//! `Material` mounted in a window: its shape reaches paint and hit test.
//!
//! `RenderPhysicalClip::hit_test` tests the clip shape before the child
//! (`crates/flui-objects/src/proxy/physical_model.rs`), so a point in a corner of a mounted
//! `Material` tells whether the configured shape, and not the default one, reached the render
//! object.

use std::cell::Cell;
use std::rc::Rc;

use flui_material::{Material, MaterialShape, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::styling::Color;
use flui_sdk::widgets::{ColoredBox, GestureDetector, SizedBox};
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
