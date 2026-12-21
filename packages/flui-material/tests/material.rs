//! `Material` mounted in a window — proves the shape actually reaches
//! paint/hit-test through the real owner-lane path-clip registration, not
//! just that `MaterialShape::to_path` computes the right geometry in
//! isolation.
//!
//! `RenderPhysicalClip::hit_test` always tests the resolved clip shape
//! before testing the child (`crates/flui-objects/src/proxy/physical_model.rs`
//! — a deliberate FLUI-wide divergence from Flutter, which gates this on
//! `_clipper != null`). For the `PathClip` variant `Material` uses,
//! `compute_clip` calls `flui_interaction::pointer::resolve_path_clip_target`
//! against the **actually registered** `PathClipTarget` — the same
//! `sync_path_clip_target` wiring `create_render_object`/`update_render_object`
//! install during a real mount. So a corner-point hit-test through a fully
//! mounted `Material` exercises the live registration end to end: if
//! `sync_path_clip_target` ever stopped forwarding the configured `shape`
//! (e.g. closed over a stale/default value instead), these tests would flip.

use std::cell::Cell;
use std::rc::Rc;

use flui_material::{Material, MaterialShape, Theme, ThemeData};
use flui_objects::RenderPhysicalShape;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::geometry::{Point, Radius, Rect, Size};
use flui_sdk::painting::styling::{BorderRadius, Color};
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
        "Material's registered Stadium clip must exclude this corner point from hit-testing, \
         so the wrapped GestureDetector never sees the tap"
    );
    t.finish();
}

/// The path a `Material` fills its surface and clips its child by is still
/// the one shape it was made as: a rectangle for the default shape, a rounded
/// rectangle with its radii for the others. The engine draws and clips such
/// a path as that shape; a path edited after its constructor is a free-form
/// contour to it, tessellated for each fill and walked edge by edge for each
/// clip.
pub fn a_material_shape_path_is_still_the_one_shape_it_was_made_as() {
    let size = Size::new(170.0, 120.0);
    let bounds = Rect::from_origin_size(Point::ZERO, size);
    assert_eq!(
        MaterialShape::rectangle().to_path(size).rect_hint(),
        Some(bounds)
    );
    for shape in [
        MaterialShape::RoundedRect(BorderRadius::all(Radius::circular(28.0))),
        MaterialShape::Stadium,
    ] {
        assert_eq!(
            shape.to_path(size).rrect_hint(),
            Some(shape.to_rrect(size)),
            "{shape:?}"
        );
    }
}

/// The fill color the one mounted `Material` paints.
fn painted_color(t: &mut Tester) -> Color {
    t.frame()
        .read::<RenderPhysicalShape, Color>(&find::root(), RenderPhysicalShape::color)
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
