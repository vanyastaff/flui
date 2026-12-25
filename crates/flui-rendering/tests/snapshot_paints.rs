//! What a layer tree's snapshot says of the paint a command draws with.

use flui_foundation::geometry::Point;
use flui_layer::{Layer, LayerTree, PictureLayer};
use flui_painting::Canvas;
use flui_painting::paint::{Paint, Path};
use flui_painting::styling::Color;
use flui_rendering::testing::serialize_layer_tree;

/// The line a snapshot writes for a triangle drawn with `paint`.
fn drawn_with(paint: &Paint) -> String {
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 3.0));
    path.line_to(Point::new(40.0, 9.0));
    path.line_to(Point::new(11.0, 30.0));
    path.close();
    let mut canvas = Canvas::new();
    canvas.draw_path(&path, paint);
    let tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
    let snapshot = serialize_layer_tree(&tree);
    snapshot
        .lines()
        .find(|line| line.trim_start().starts_with("DrawPath"))
        .unwrap_or_else(|| panic!("no path in:\n{snapshot}"))
        .trim_start()
        .to_owned()
}

/// A paint is its style and colour, and after them only what it departs from
/// the default in: its width for a stroke, ` aliased` with anti-aliasing off,
/// ` shares_edges` for a fill that says it shares its edges. So a snapshot
/// taken before a field existed still matches, and a test that reads the lines
/// sees a paint that left the default.
#[test]
fn a_snapshot_names_what_a_paint_departs_from_the_default_in() {
    let fill = Paint::fill(Color::RED);
    assert!(
        drawn_with(&fill).ends_with(" pts=4 fill #FF0000FF"),
        "{}",
        drawn_with(&fill)
    );
    assert!(
        drawn_with(&fill.clone().with_shared_edges(true)).ends_with(" fill #FF0000FF shares_edges")
    );
    assert!(drawn_with(&fill.clone().with_anti_alias(false)).ends_with(" fill #FF0000FF aliased"));
    assert!(
        drawn_with(&fill.with_anti_alias(false).with_shared_edges(true))
            .ends_with(" fill #FF0000FF aliased shares_edges")
    );
    let stroke = drawn_with(&Paint::stroke(Color::RED, 2.5));
    assert!(
        stroke.ends_with(" stroke #FF0000FF stroke=2.50"),
        "{stroke}"
    );
}
