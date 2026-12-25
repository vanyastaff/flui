//! A dashed stroke lies on the solid stroke of its path, under a transform
//! that turns and stretches it unevenly, and a dashed stroke drawn solid is
//! reported in the frame's counters.

use flui_foundation::geometry::Point;
use flui_layer::{Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{Paint, Path, StrokeCap},
    styling::Color,
};

const SIZE: (u32, u32) = (160, 160);

/// A cubic that bends both ways.
fn s_curve() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(0.0, 0.0));
    path.cubic_to(
        Point::new(20.0, 60.0),
        Point::new(60.0, -60.0),
        Point::new(80.0, 0.0),
    );
    path
}

/// `path` stroked with `paint` in white over black, turned by 0.5 radians
/// and stretched 1.6 across and 0.9 down.
fn scene(path: &Path, paint: &Paint) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, 160.0, 160.0),
        &Paint::fill(Color::BLACK),
    );
    canvas.translate(30.0, 50.0);
    canvas.rotate(0.5);
    canvas.scale(1.6, 0.9);
    canvas.draw_path(path, paint);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The red channel of each pixel of `rgba`.
fn reds(rgba: &[u8]) -> Vec<i32> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| i32::from(pixel[0]))
        .collect()
}

/// The dashes of an oval, its four cubics turned and stretched unevenly, ink
/// no pixel past the oval stroked solid by more than antialiasing does, and
/// ink much of it. A walk that cut its dashes as chords of a coarser
/// flattening than the stroke's left them off the curve, inking past the
/// solid stroke's inner edge.
#[test]
fn a_dashed_curve_lies_within_its_solid_stroke() {
    use flui_foundation::geometry::Rect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut path = Path::new();
    path.add_oval(Rect::from_xywh(0.0, -20.0, 80.0, 50.0));
    let mut solid = Paint::stroke(Color::WHITE, 12.0);
    solid.stroke_cap = StrokeCap::Butt;
    let dashed = solid.clone().with_dash(vec![7.0, 5.0], 2.0);

    let solid_ink = reds(
        &renderer
            .render_scene(&scene(&path, &solid), SIZE)
            .expect("the solid stroke renders"),
    );
    let dashed_ink = reds(
        &renderer
            .render_scene(&scene(&path, &dashed), SIZE)
            .expect("the dashed stroke renders"),
    );
    let excess: Vec<i32> = dashed_ink
        .iter()
        .zip(&solid_ink)
        .map(|(dash, line)| (dash - line).max(0))
        .collect();
    // Where both edges are the same curve flattened apart, they differ by a
    // sample of four at most; dashes cut as chords at half a device pixel
    // ink two samples past it and more than thrice the sum (measured: 6
    // pixels past one sample and a sum of 3445, against none and 957).
    let (most, sum) = (
        excess.iter().max().copied().unwrap_or(0),
        excess.iter().sum::<i32>(),
    );
    assert!(
        most <= 64 && sum <= 1800,
        "the dashes ink past the solid stroke: {most} at most, {sum} in all"
    );
    let (dash_sum, solid_sum) = (
        dashed_ink.iter().sum::<i32>(),
        solid_ink.iter().sum::<i32>(),
    );
    assert!(
        dash_sum * 10 > solid_sum * 4 && dash_sum * 10 < solid_sum * 8,
        "the dashes ink {dash_sum} of the solid stroke's {solid_sum}"
    );
}

/// A dash pattern that is not valid draws its stroke solid and is reported
/// once by the frame that tessellates it; the next frame draws it from the
/// path cache and reports none.
#[test]
fn a_dashed_stroke_drawn_solid_is_reported() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    let path = s_curve();
    let refused = Paint::stroke(Color::WHITE, 6.0).with_dash(vec![-4.0, 4.0], 0.0);
    let valid = Paint::stroke(Color::WHITE, 6.0).with_dash(vec![4.0, 4.0], 0.0);

    capture
        .render_scene(&scene(&path, &valid))
        .expect("the valid pattern renders");
    assert_eq!(capture.counters().dashed_strokes_drawn_solid, 0);

    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&path, &refused))
        .expect("the refused pattern renders");
    assert_eq!(
        capture.counters().dashed_strokes_drawn_solid,
        1,
        "the pattern drawn solid is reported"
    );
    let ink = reds(&capture.read_rgba().expect("the frame reads back"));
    assert!(
        ink.iter().filter(|&&red| red > 200).count() > 200,
        "the refused pattern draws its stroke"
    );

    capture.mark_full_repaint();
    capture
        .render_scene(&scene(&path, &refused))
        .expect("the second frame renders");
    assert_eq!(
        capture.counters().dashed_strokes_drawn_solid,
        0,
        "a stroke drawn from the path cache is not reported again"
    );
}
