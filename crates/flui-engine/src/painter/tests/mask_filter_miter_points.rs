//! GPU readback and route tests for `MaskFilter`, `stroke_miter_limit`, and
//! `PointMode` (ADR-0455).

use super::*;
use flui_foundation::geometry::{Offset, Point, RRect};
use flui_painting::{
    Canvas,
    paint::{BlurStyle, MaskFilter, Paint, Path, PointMode, StrokeCap, StrokeJoin},
    styling::Color,
};

use crate::record::command_ir::DrawItem;

const SIZE: u32 = 128;

fn mask_filter_paint(style: BlurStyle, sigma: f64) -> Paint {
    let filter = MaskFilter::blur(style, sigma).expect("positive finite sigma");
    Paint::fill(Color::RED).with_mask_filter(filter)
}

/// All four `BlurStyle` variants on an analytic SDF rounded rectangle stay on
/// the single-pass `shadow.wgsl` route (0 extra offscreen passes) and produce
/// distinct interior, inner-edge, and exterior coverage.
#[test]
fn mask_filter_readback_analytic_sdf() {
    let (device, queue) = test_device_and_queue();
    let rrect = RRect::from_rect_circular(Rect::from_xywh(34.0, 34.0, 60.0, 60.0), 6.0);
    let sigma = 6.0;

    let render_style = |style: BlurStyle| {
        let mut offscreen_shadow_items = 0usize;
        let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            painter.draw_rrect(rrect, &mask_filter_paint(style, sigma));
            offscreen_shadow_items = painter
                .draw_order
                .iter()
                .filter(|item| matches!(item, DrawItem::PathShadow(_)))
                .count();
        });
        assert_eq!(
            offscreen_shadow_items, 0,
            "analytic SDF MaskFilter ({style:?}) must use 0 offscreen passes"
        );
        rgba
    };

    let normal = render_style(BlurStyle::Normal);
    let solid = render_style(BlurStyle::Solid);
    let outer = render_style(BlurStyle::Outer);
    let inner = render_style(BlurStyle::Inner);

    // Centre of the box (64, 64), just inside the left edge (36, 64), and
    // just outside the left edge (28, 64).
    let sample = |rgba: &[u8], x: u32, y: u32| pixel_at(rgba, SIZE, x, y)[0];

    // Normal: blurred both inside and outside.
    assert!(
        sample(&normal, 64, 64) > 200,
        "Normal centre should be bright"
    );
    assert!(
        (20..220).contains(&sample(&normal, 36, 64)),
        "Normal inner edge should be softened, got {}",
        sample(&normal, 36, 64)
    );
    assert!(
        (20..180).contains(&sample(&normal, 28, 64)),
        "Normal exterior should glow, got {}",
        sample(&normal, 28, 64)
    );

    // Solid: crisp opaque interior even near the edge, fuzzy exterior.
    assert_eq!(sample(&solid, 64, 64), 255, "Solid centre must be opaque");
    assert_eq!(
        sample(&solid, 36, 64),
        255,
        "Solid inner edge must remain opaque"
    );
    assert!(
        (20..180).contains(&sample(&solid, 28, 64)),
        "Solid exterior should glow, got {}",
        sample(&solid, 28, 64)
    );

    // Outer: transparent interior, fuzzy exterior.
    assert_eq!(sample(&outer, 64, 64), 0, "Outer centre must be empty");
    assert_eq!(sample(&outer, 36, 64), 0, "Outer inner edge must be empty");
    assert!(
        (20..180).contains(&sample(&outer, 28, 64)),
        "Outer exterior should glow, got {}",
        sample(&outer, 28, 64)
    );

    // Inner: blurred interior, transparent exterior.
    assert!(
        sample(&inner, 64, 64) > 200,
        "Inner centre should be bright"
    );
    assert!(
        (20..220).contains(&sample(&inner, 36, 64)),
        "Inner inner edge should be softened, got {}",
        sample(&inner, 36, 64)
    );
    assert_eq!(
        sample(&inner, 28, 64),
        0,
        "Inner exterior must be completely empty"
    );
}

/// All four `BlurStyle` variants on an arbitrary non-SDF path lower onto a
/// single `DrawItem::PathShadow` (coverage mask + two separable blur passes)
/// and match `Normal`, `Solid`, `Outer`, and `Inner` semantics.
#[test]
fn mask_filter_readback_arbitrary_path() {
    let (device, queue) = test_device_and_queue();
    let mut triangle = Path::new();
    triangle.move_to(Point::new(64.0, 24.0));
    triangle.line_to(Point::new(104.0, 100.0));
    triangle.line_to(Point::new(24.0, 100.0));
    triangle.close();
    let sigma = 5.0;

    let render_style = |style: BlurStyle| {
        let mut path_shadow_items = 0usize;
        let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            painter.draw_path(&triangle, &mask_filter_paint(style, sigma));
            path_shadow_items = painter
                .draw_order
                .iter()
                .filter(|item| matches!(item, DrawItem::PathShadow(_)))
                .count();
        });
        assert_eq!(
            path_shadow_items, 1,
            "arbitrary path MaskFilter ({style:?}) must use one PathShadow stage"
        );
        rgba
    };

    let normal = render_style(BlurStyle::Normal);
    let solid = render_style(BlurStyle::Solid);
    let outer = render_style(BlurStyle::Outer);
    let inner = render_style(BlurStyle::Inner);

    let sample = |rgba: &[u8], x: u32, y: u32| pixel_at(rgba, SIZE, x, y)[0];

    // Deep inside triangle (64, 80), just inside bottom edge (64, 98), and
    // just below bottom edge (64, 105).
    assert!(sample(&normal, 64, 80) > 200);
    assert!((20..220).contains(&sample(&normal, 64, 98)));
    assert!((20..180).contains(&sample(&normal, 64, 105)));

    assert_eq!(sample(&solid, 64, 80), 255);
    assert_eq!(sample(&solid, 64, 98), 255);
    assert!((20..180).contains(&sample(&solid, 64, 105)));

    assert_eq!(sample(&outer, 64, 80), 0);
    assert_eq!(sample(&outer, 64, 98), 0);
    assert!((20..180).contains(&sample(&outer, 64, 105)));

    assert!(sample(&inner, 64, 80) > 200);
    assert!((20..220).contains(&sample(&inner, 64, 98)));
    assert_eq!(sample(&inner, 64, 105), 0);
}

/// An image and a vertex mesh drawn with
/// a mask filter, which no route blurs, are counted once each under
/// `RefusedOps::dropped_mask_filters`, and the frame renders them sharp: a
/// pixel just inside each holds its colour and a pixel just outside the
/// background.
///
/// Red-check: return `false` from the image arm of
/// `DrawOp::drops_mask_filter` and the count is one.
///
/// ```diff
/// /crates/flui-painting/src/display_list/finite.rs
/// -            | DrawOp::Atlas { paint, .. } => paint.as_deref().is_some_and(blurs),
/// +            | DrawOp::Atlas { paint, .. } => {
/// +                let _ = paint;
/// +                false
/// +            }
/// ```
#[test]
fn an_image_and_a_mesh_with_a_mask_filter_draw_sharp_and_count_once() {
    use flui_painting::{
        VertexMesh,
        paint::{Image, VertexBlendMode, VertexMode},
    };

    let (device, queue) = test_device_and_queue();
    let blurred = mask_filter_paint(BlurStyle::Normal, 6.0);
    let mut recording = Canvas::new();
    recording.draw_image(
        Image::solid_color(4, 4, Color::GREEN),
        Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        Some(&Paint::fill(Color::WHITE).with_mask_filter(
            MaskFilter::blur(BlurStyle::Normal, 6.0).expect("positive finite sigma"),
        )),
    );
    recording.draw_vertices(
        VertexMesh::new(
            VertexMode::Triangles,
            vec![
                Point::new(72.0, 16.0),
                Point::new(112.0, 16.0),
                Point::new(72.0, 56.0),
            ],
            None,
            None,
            vec![0, 1, 2],
        ),
        VertexBlendMode::Modulate,
        &blurred,
    );
    let list = recording.finish();
    assert_eq!(
        list.refused().dropped_mask_filters,
        2,
        "{:?}",
        list.refused()
    );

    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
    });
    let pixel = |x: u32, y: u32| pixel_at(&rgba, SIZE, x, y);
    assert_eq!(pixel(17, 32), [0, 255, 0, 255], "inside the image");
    assert_eq!(pixel(14, 32), [0, 0, 0, 255], "beside the image, unblurred");
    assert_eq!(pixel(74, 18), [255, 0, 0, 255], "inside the mesh");
    assert_eq!(pixel(74, 13), [0, 0, 0, 255], "above the mesh, unblurred");
}

/// A circle of radius zero or less drawn through a shader and a mask filter,
/// filled or stroked, draws as the same paint without the mask filter: the
/// renderer's own rule for a circle with no radius holds. A canvas stops a
/// negative radius in a debug build; a painter receives one from a release
/// canvas.
///
/// Red-check: drop `r > 0.0` from `FramePainter::draw_circle` and a
/// negative radius takes the blurred route.
///
/// ```diff
/// src/painter/draw.rs
/// -        if r > 0.0
/// -            && self.draw_mask_blurred_shader(
/// +        if self.draw_mask_blurred_shader(
/// ```
#[test]
fn a_shaded_circle_of_no_radius_draws_as_without_its_mask_filter() {
    let (device, queue) = test_device_and_queue();
    let flat = flui_painting::paint::Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(1.0, 0.0),
        [Color::BLUE, Color::BLUE],
    );
    for (name, paint) in [
        ("filled", Paint::fill(Color::RED)),
        ("stroked", Paint::stroke(Color::RED, 8.0)),
    ] {
        let paint = paint.with_shader(flat.clone());
        for radius in [0.0, -4.0] {
            let draw = |paint: &Paint| {
                render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
                    painter.draw_circle(Point::new(64.0, 64.0), radius, paint);
                })
            };
            let blurred = paint.clone().with_mask_filter(
                MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a positive sigma"),
            );
            assert!(
                draw(&blurred) == draw(&paint),
                "{name} circle of radius {radius} draws as without its mask filter"
            );
        }
    }
}

/// `Paint::stroke_miter_limit` controls the miter-to-bevel threshold on acute
/// corners without colliding in the path tessellation cache.
#[test]
fn miter_limit_readback() {
    let (device, queue) = test_device_and_queue();

    // Acute V pointing right with vertex at (60, 64): half-angle ~10.3 deg,
    // miter ratio 1 / sin(10.3 deg) ~= 5.6. With stroke width 12, a full miter
    // tip reaches x ~= 60 + 6 * 5.6 ~= 93.5, while a bevel stops near x = 61.
    let mut acute_v = Path::new();
    acute_v.move_to(Point::new(16.0, 56.0));
    acute_v.line_to(Point::new(60.0, 64.0));
    acute_v.line_to(Point::new(16.0, 72.0));

    let paint_high = Paint::stroke(Color::RED, 12.0)
        .with_stroke_join(StrokeJoin::Miter)
        .with_stroke_miter_limit(8.0);
    let paint_low = Paint::stroke(Color::RED, 12.0)
        .with_stroke_join(StrokeJoin::Miter)
        .with_stroke_miter_limit(2.0);

    // Draw both in the same frame at different vertical offsets to also verify
    // `PathCache` distinguishes `stroke_miter_limit`.
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        painter.save();
        painter.translate(Offset::new(0.0, -24.0));
        painter.draw_path(&acute_v, &paint_high);
        painter.restore();

        painter.save();
        painter.translate(Offset::new(0.0, 24.0));
        painter.draw_path(&acute_v, &paint_low);
        painter.restore();
    });

    // At x = 80 (well past the bevel at ~66, well inside the miter tip at ~94):
    // top V (y = 40, limit 8.0) must be lit; bottom V (y = 88, limit 2.0) must be bevelled off.
    let miter_tip = pixel_at(&rgba, SIZE, 80, 40);
    let bevel_cut = pixel_at(&rgba, SIZE, 80, 88);
    assert!(
        miter_tip[0] > 200,
        "miter limit 8.0 must keep acute miter tip lit at (80, 40), got {miter_tip:?}"
    );
    assert_eq!(
        bevel_cut[0], 0,
        "miter limit 2.0 must bevel acute corner before (80, 88), got {bevel_cut:?}"
    );
}

/// The miter limit is SVG's: a join keeps its miter while the miter's length, inner corner to
/// outer tip, is at most `limit` stroke widths, `1 / sin(θ / 2)` for the angle `θ` between the
/// segments. A right angle's ratio is √2, so it bevels at a limit of 1.2 and keeps its miter at
/// exactly √2 and at 1.5; a limit of 1 or less, negative and zero included, bevels every join and
/// draws. A dashed stroke whose one dash covers the path joins as the solid one does.
#[test]
fn a_miter_limit_is_the_svg_ratio_and_below_one_bevels_every_join() {
    let (device, queue) = test_device_and_queue();
    // A right angle with its outer corner at (88, 32) for a stroke 16 wide: the bevel cuts the
    // corner along x - 80 + 40 - y = 8, so (83, 37) is inside the bevel and (86, 34) past it,
    // inside the miter.
    let mut right_angle = Path::new();
    right_angle.move_to(Point::new(20.0, 40.0));
    right_angle.line_to(Point::new(80.0, 40.0));
    right_angle.line_to(Point::new(80.0, 100.0));
    // The acute V of `miter_limit_readback`, ratio about 5.6: a miter reaches x ~= 93.5, a bevel
    // stops near x = 61.
    let mut acute_v = Path::new();
    acute_v.move_to(Point::new(16.0, 56.0));
    acute_v.line_to(Point::new(60.0, 64.0));
    acute_v.line_to(Point::new(16.0, 72.0));
    /// A stroked corner: where its body is drawn, where its bevel is, and where only its miter
    /// reaches.
    struct Corner<'a> {
        path: &'a Path,
        width: f64,
        body: (u32, u32),
        join: (u32, u32),
        tip: (u32, u32),
    }
    let right = Corner {
        path: &right_angle,
        width: 16.0,
        body: (40, 40),
        join: (83, 37),
        tip: (86, 34),
    };
    let acute = Corner {
        path: &acute_v,
        width: 12.0,
        body: (30, 59),
        join: (60, 64),
        tip: (80, 64),
    };
    let cases = [
        (&right, 1.5, true),
        (&right, std::f64::consts::SQRT_2, true),
        (&right, 1.2, false),
        (&acute, 0.5, false),
        (&acute, 0.0, false),
        (&acute, -2.0, false),
    ];
    let solid_and_dashed = cases
        .into_iter()
        .flat_map(|case| [(case, false), (case, true)]);
    for ((corner, limit, mitred), dashed) in solid_and_dashed {
        let Corner {
            path,
            width,
            body: (body_x, body_y),
            join: (join_x, join_y),
            tip: (tip_x, tip_y),
        } = *corner;
        let paint = Paint::stroke(Color::RED, width)
            .with_stroke_join(StrokeJoin::Miter)
            .with_stroke_miter_limit(limit);
        let paint = if dashed {
            paint.with_dash(vec![1000.0, 1.0], 0.0)
        } else {
            paint
        };
        let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            painter.draw_path(path, &paint);
        });
        let body = pixel_at(&rgba, SIZE, body_x, body_y);
        let tip = pixel_at(&rgba, SIZE, tip_x, tip_y);
        let join = pixel_at(&rgba, SIZE, join_x, join_y);
        assert!(
            join[0] > 200,
            "limit {limit}, dashed {dashed}: the join is filled at ({join_x}, {join_y}), got {join:?}"
        );
        assert!(
            body[0] > 200,
            "limit {limit}, dashed {dashed}: the stroke is drawn at ({body_x}, {body_y}), got {body:?}"
        );
        if mitred {
            assert!(
                tip[0] > 200,
                "limit {limit}, dashed {dashed}: the join keeps its miter at ({tip_x}, {tip_y}), got {tip:?}"
            );
        } else {
            assert_eq!(
                tip[0], 0,
                "limit {limit}, dashed {dashed}: the join is bevelled before ({tip_x}, {tip_y}), got {tip:?}"
            );
        }
    }
}

/// `PointMode::Points` fills solid discs for `StrokeCap::Round` and solid
/// centered squares (respecting the active transform) for `StrokeCap::Square`
/// and `StrokeCap::Butt` (ADR-0455 §4).
#[test]
fn square_points_readback() {
    let (device, queue) = test_device_and_queue();

    let mut canvas = Canvas::new();
    // 1. Round point at (32, 32), diameter 16: must be a filled disc, not a hollow ring.
    canvas.draw_points_with_mode(
        PointMode::Points,
        vec![Point::new(32.0, 32.0)],
        &Paint::stroke(Color::BLUE, 16.0).with_stroke_cap(StrokeCap::Round),
    );
    // 2. Butt point at (96, 32), side 16: filled axis-aligned square.
    canvas.draw_points_with_mode(
        PointMode::Points,
        vec![Point::new(96.0, 32.0)],
        &Paint::stroke(Color::GREEN, 16.0).with_stroke_cap(StrokeCap::Butt),
    );
    // 3. Square point at (64, 88), side 16, rotated 45 deg around its centre:
    //    becomes a diamond reaching +/- 8*sqrt(2) ~= +/- 11.3 along axes,
    //    while axis-aligned corners at (+/- 7, +/- 7) lie outside (|x|+|y| = 14 > 11.3).
    canvas.save();
    canvas.translate(64.0, 88.0);
    canvas.rotate(std::f64::consts::FRAC_PI_4);
    canvas.draw_points_with_mode(
        PointMode::Points,
        vec![Point::new(0.0, 0.0)],
        &Paint::stroke(Color::RED, 16.0).with_stroke_cap(StrokeCap::Square),
    );
    canvas.restore();

    let list = canvas.finish();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
    });

    // Round point: centre is filled blue, corner at (+7, +7) (dist ~9.9 > 8) is black.
    assert!(
        pixel_at(&rgba, SIZE, 32, 32)[2] > 200,
        "Round point centre must be filled, got {:?}",
        pixel_at(&rgba, SIZE, 32, 32)
    );
    assert_eq!(
        pixel_at(&rgba, SIZE, 39, 39)[2],
        0,
        "Round point corner outside radius must be black"
    );

    // Butt point: centre and inner corner (+6, +6) are filled green.
    assert!(
        pixel_at(&rgba, SIZE, 96, 32)[1] > 200,
        "Butt point centre must be filled"
    );
    assert!(
        pixel_at(&rgba, SIZE, 102, 38)[1] > 200,
        "Butt point inner corner must be filled square"
    );

    // Rotated Square point: centre and rotated vertex at (64 + 10, 88) are red,
    // while unrotated corner (64 + 7, 88 + 7) is outside the 45 deg diamond.
    assert!(
        pixel_at(&rgba, SIZE, 64, 88)[0] > 200,
        "Rotated Square point centre must be filled"
    );
    assert!(
        pixel_at(&rgba, SIZE, 74, 88)[0] > 200,
        "Rotated Square point diamond tip at (74, 88) must be filled, got {:?}",
        pixel_at(&rgba, SIZE, 74, 88)
    );
    assert_eq!(
        pixel_at(&rgba, SIZE, 71, 95)[0],
        0,
        "Rotated Square point must not fill unrotated corner (71, 95)"
    );
}

/// Replays `list` through the layer dispatcher onto a black target.
fn render_list(list: &flui_painting::DisplayList) -> Vec<u8> {
    let (device, queue) = test_device_and_queue();
    render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(list, &mut dispatcher);
    })
}

/// `PointMode::Polygon` is one open polyline, as in `dart:ui`: nothing joins the last point
/// back to the first. FLUI strokes it as one path whatever the paint's style, so a corner takes
/// the paint's join and a translucent corner is covered once, where Skia and Impeller stroke
/// each segment apart with no join (ADR-0455 §4).
#[test]
fn a_polygon_is_one_open_polyline_stroked_with_its_join() {
    // A right angle at (100, 30), stroke 16 wide, butt caps.
    let draw = |paint: Paint| {
        let points = vec![
            Point::new(20.0, 30.0),
            Point::new(100.0, 30.0),
            Point::new(100.0, 110.0),
        ];
        let mut canvas = Canvas::new();
        canvas.draw_points_with_mode(PointMode::Polygon, points, &paint);
        render_list(&canvas.finish())
    };
    let red =
        |join: StrokeJoin| Paint::stroke(Color::rgba(255, 0, 0, 128), 16.0).with_stroke_join(join);

    let rgba = draw(red(StrokeJoin::Miter));
    let body = pixel_at(&rgba, SIZE, 60, 30)[0];
    assert!(
        body > 100,
        "the first segment is drawn at (60, 30), got {body}"
    );
    // (107, 23) lies past the first segment's butt end and above the second's, more than half
    // a width from the corner: only a miter join reaches it.
    let miter_tip = pixel_at(&rgba, SIZE, 107, 23)[0];
    assert!(
        miter_tip.abs_diff(body) <= 8,
        "the corner is mitred at (107, 23): {miter_tip} against the body's {body}"
    );
    // (95, 35) lies inside both segments: two strokes drawn apart blend there twice.
    let inner_corner = pixel_at(&rgba, SIZE, 95, 35)[0];
    assert!(
        inner_corner.abs_diff(body) <= 8,
        "the corner is covered once at (95, 35): {inner_corner} against the body's {body}"
    );
    // (60, 70) lies on the segment a closed polygon would add from (100, 110) to (20, 30).
    assert_eq!(
        pixel_at(&rgba, SIZE, 60, 70),
        [0, 0, 0, 255],
        "the polyline is open: no segment returns to the first point"
    );

    // A round join of radius 8 reaches (105, 25), 7.1 from the corner, and not the miter tip;
    // a bevel, cut from (100, 22) to (108, 30), reaches neither.
    let round = draw(red(StrokeJoin::Round));
    assert!(
        pixel_at(&round, SIZE, 105, 25)[0].abs_diff(body) <= 8,
        "a round join covers (105, 25)"
    );
    assert_eq!(
        pixel_at(&round, SIZE, 107, 23)[0],
        0,
        "a round join leaves the miter tip (107, 23) empty"
    );
    let bevel = draw(red(StrokeJoin::Bevel));
    for (x, y) in [(105, 25), (107, 23)] {
        assert_eq!(
            pixel_at(&bevel, SIZE, x, y)[0],
            0,
            "a bevel join leaves ({x}, {y}) empty"
        );
    }

    // A fill paint still strokes the polyline: the triangle a fill would close stays empty.
    let mut fill = Paint::fill(Color::RED);
    fill.stroke_width = 16.0;
    let filled = draw(fill);
    assert!(
        pixel_at(&filled, SIZE, 60, 30)[0] > 200,
        "a fill paint strokes the first segment"
    );
    assert_eq!(
        pixel_at(&filled, SIZE, 80, 50),
        [0, 0, 0, 255],
        "a fill paint does not fill the triangle the points enclose"
    );
}

/// A point of width 0 or less is a hairline point, one device pixel, as a stroke of width 0 is
/// a hairline (ADR-0098 §6), whatever its cap, its style and its dash pattern; under a 2x
/// transform it stays one device pixel. Each point sits on a pixel centre, so a point two or
/// three pixels across lights the pixels beside it.
#[test]
fn a_hairline_point_draws_one_device_pixel() {
    let mut paints: Vec<(String, Paint)> = [StrokeCap::Butt, StrokeCap::Square, StrokeCap::Round]
        .into_iter()
        .map(|cap| {
            (
                format!("{cap:?} cap"),
                Paint::stroke(Color::WHITE, 0.0).with_stroke_cap(cap),
            )
        })
        .collect();
    paints.push((
        "dashed".to_owned(),
        Paint::stroke(Color::WHITE, 0.0).with_dash(vec![4.0, 2.0], 0.0),
    ));
    paints.push(("fill style".to_owned(), Paint::fill(Color::WHITE)));
    // `Paint::stroke` refuses a negative width, which a paint can still carry.
    let mut negative = Paint::stroke(Color::WHITE, 0.0);
    negative.stroke_width = -1.0;
    paints.push(("negative width".to_owned(), negative));

    for (label, paint) in paints {
        let mut canvas = Canvas::new();
        canvas.draw_points_with_mode(PointMode::Points, vec![Point::new(40.5, 40.5)], &paint);
        canvas.save();
        canvas.scale(2.0, 2.0);
        canvas.draw_points_with_mode(PointMode::Points, vec![Point::new(40.25, 20.25)], &paint);
        canvas.restore();
        let rgba = render_list(&canvas.finish());
        for (x, y) in [(40, 40), (80, 40)] {
            let lit = pixel_at(&rgba, SIZE, x, y)[0];
            assert!(
                lit > 100,
                "{label}: the hairline point at ({x}, {y}) is drawn, got {lit}"
            );
            for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                let beside = pixel_at(&rgba, SIZE, nx, ny)[0];
                assert!(
                    beside <= 16,
                    "{label}: the hairline point at ({x}, {y}) is one device pixel, \
                     ({nx}, {ny}) beside it is lit to {beside}"
                );
            }
        }
    }
}

/// Every SDF shape (`draw_rect`, `draw_rrect`, `draw_rsuperellipse`,
/// `draw_circle`, `draw_oval`) with `Paint::mask_filter` and no shader blurs
/// when stroked across all four `BlurStyle` variants, and blurs when filled
/// across all 29 `BlendMode` variants without wiping pixels outside its blur
/// halo (ADR-0455 §2).
///
/// Red-check: drop the `draw_path` fallback in `shapes.rs` and unshaded
/// stroked shapes or non-`SrcOver` filled shapes draw sharp; drop
/// `FOREGROUND_IS_COVERAGE` in `advanced_blend.wgsl` and `Clear`, `Src`,
/// `SrcIn`, `SrcOut`, `DstIn`, `DstAtop`, `Modulate`, and `Plus` fail on the
/// blurred fringe or wipe the tile's corners outside the halo.
///
/// ```diff
/// src/record/batches/shapes.rs
///                  &flui_painting::paint::Path::rectangle(rect),
/// -                paint,
/// +                &{
/// +                    let mut sharp = paint.clone();
/// +                    sharp.mask_filter = None;
/// +                    sharp
/// +                },
/// ```
///
/// ```diff
/// src/shaders/advanced_blend.wgsl
/// -    if (blend.mode & FOREGROUND_IS_COVERAGE) != 0u && mode <= BLEND_MODULATE {
/// +    if false {
/// ```
#[test]
fn mask_filter_shapes_blur_strokes_and_every_blend_mode() {
    use flui_foundation::geometry::RSuperellipse;

    let (device, queue) = test_device_and_queue();
    let render_texture_rgba = |clear: wgpu::Color, draw: &mut dyn FnMut(&mut FramePainter)| {
        let (target, _) = crate::tests::support::create_target(
            &device,
            "mask filter blend target",
            SIZE,
            SIZE,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            READBACK_FORMAT,
            (SIZE, SIZE),
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter.begin_frame().expect("frame begins");
        draw(&mut painter);
        painter
            .render_to_texture_with_load(&target, wgpu::LoadOp::Clear(clear), &mut encoder)
            .expect("render_to_texture_with_load succeeds");
        painter.submit_encoder(encoder).expect("submit");
        painter.finish_frame();
        crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE)
    };
    let box_rect = Rect::from_ltrb(36.0, 36.0, 92.0, 92.0);
    let rrect = RRect::from_rect_circular(box_rect, 8.0);
    let rse = RSuperellipse::from_rect_circular(box_rect, 8.0);
    let oval_rect = Rect::from_ltrb(32.0, 36.0, 96.0, 92.0);

    // 1. All 5 shapes stroked (width 8, outer ink edge at y = 32, inner ink
    //    edge at y = 40 along x = 64) across all 4 `BlurStyle`s.
    type DrawShape = fn(&mut FramePainter, &Paint);
    let draw_rect_fn: DrawShape = |p, paint| {
        p.draw_rect(Rect::from_ltrb(36.0, 36.0, 92.0, 92.0), paint);
    };
    let draw_rrect_fn: DrawShape = |p, paint| {
        p.draw_rrect(
            RRect::from_rect_circular(Rect::from_ltrb(36.0, 36.0, 92.0, 92.0), 8.0),
            paint,
        );
    };
    let draw_rse_fn: DrawShape = |p, paint| {
        p.draw_rsuperellipse(
            RSuperellipse::from_rect_circular(Rect::from_ltrb(36.0, 36.0, 92.0, 92.0), 8.0),
            paint,
        );
    };
    let draw_circle_fn: DrawShape = |p, paint| {
        p.draw_circle(Point::new(64.0, 64.0), 28.0, paint);
    };
    let draw_oval_fn: DrawShape = |p, paint| {
        p.draw_oval(Rect::from_ltrb(32.0, 36.0, 96.0, 92.0), paint);
    };
    let shape_draws: [(&str, DrawShape); 5] = [
        ("rect", draw_rect_fn),
        ("rrect", draw_rrect_fn),
        ("rsuperellipse", draw_rse_fn),
        ("circle", draw_circle_fn),
        ("oval", draw_oval_fn),
    ];

    for (shape_name, draw_shape) in shape_draws {
        let render_stroke = |style: BlurStyle| {
            let filter = MaskFilter::blur(style, 4.0).expect("positive sigma");
            let paint = Paint::stroke(Color::RED, 8.0).with_mask_filter(filter);
            render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
                draw_shape(painter, &paint);
            })
        };
        let normal = render_stroke(BlurStyle::Normal);
        let solid = render_stroke(BlurStyle::Solid);
        let outer = render_stroke(BlurStyle::Outer);
        let inner = render_stroke(BlurStyle::Inner);
        let sample = |rgba: &[u8], x: u32, y: u32| pixel_at(rgba, SIZE, x, y)[0];

        // Along x = 64: stroke band spans y in [32, 40] (mid-band y = 36),
        // exterior halo at y = 29, interior hole halo at y = 43, deep centre y = 64.
        assert!(
            (40..235).contains(&sample(&normal, 64, 36)),
            "{shape_name} Normal stroke mid-band should be softened by blur, got {}",
            sample(&normal, 64, 36)
        );
        assert!(
            (15..180).contains(&sample(&normal, 64, 29)),
            "{shape_name} Normal stroke should glow outside at (64, 29), got {}",
            sample(&normal, 64, 29)
        );
        assert_eq!(
            sample(&normal, 64, 64),
            0,
            "{shape_name} Normal stroke deep hole centre stays empty"
        );

        assert_eq!(
            sample(&solid, 64, 36),
            255,
            "{shape_name} Solid stroke mid-band must remain opaque"
        );
        assert!(
            (15..180).contains(&sample(&solid, 64, 29)),
            "{shape_name} Solid stroke must glow outside"
        );

        assert_eq!(
            sample(&outer, 64, 36),
            0,
            "{shape_name} Outer stroke band must be empty"
        );
        assert!(
            (15..180).contains(&sample(&outer, 64, 29)),
            "{shape_name} Outer stroke must glow outside"
        );
        assert!(
            (15..180).contains(&sample(&outer, 64, 43)),
            "{shape_name} Outer stroke must glow into inner hole"
        );

        assert!(
            (40..235).contains(&sample(&inner, 64, 36)),
            "{shape_name} Inner stroke mid-band must be lit"
        );
        assert_eq!(
            sample(&inner, 64, 29),
            0,
            "{shape_name} Inner stroke outside must be empty"
        );
    }

    // 2. All 29 `BlendMode`s on a blurred circle of radius 22 at (64, 64) with
    //    `sigma = 4.0` (blur reach ~13 px, so `tile.output` covers roughly
    //    [29, 99] x [29, 99]; pixel (31, 31) lies inside `tile.output`'s
    //    top-left corner at distance 46.7 > 22 + 13 = 35 from the centre, so
    //    its blurred coverage is 0 and destination-replacing modes must leave
    //    the destination untouched there!).
    let destination = Color::rgba(200, 120, 60, 255);
    let source = Color::rgba(40, 220, 100, 180);
    let filter = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("positive sigma");
    let premul = |c: Color| {
        let [r, g, b, a] = c.to_rgba_f32_array();
        [r * a, g * a, b * a, a]
    };

    // Measure exact tile coverage from white-over-black `SrcOver` at centre
    // (64, 64), fringe (42, 64) on the circle's left edge r = 22, tile corner
    // (31, 31), and far corner (4, 4).
    let mask_rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        painter.draw_circle(
            Point::new(64.0, 64.0),
            22.0,
            &Paint::fill(Color::WHITE).with_mask_filter(filter),
        );
    });
    let cov_at = |x: u32, y: u32| f32::from(pixel_at(&mask_rgba, SIZE, x, y)[0]) / 255.0;
    let cov_center = cov_at(64, 64);
    let cov_fringe = cov_at(42, 64);
    let cov_tile_corner = cov_at(31, 31);
    assert!(
        cov_center > 0.98,
        "precondition: centre is covered ({cov_center})"
    );
    assert!(
        (0.35..0.65).contains(&cov_fringe),
        "precondition: edge is half-covered ({cov_fringe})"
    );
    assert_eq!(
        cov_tile_corner, 0.0,
        "precondition: tile corner (31, 31) has zero coverage"
    );

    let dst_pm = premul(destination);
    let dst_u8 = destination.to_rgba8();
    for mode in crate::shaders::ALL_BLEND_MODES {
        let blended_pm = premul(source.blend(destination, mode));
        let expected_at = |cov: f32| -> [u8; 4] {
            std::array::from_fn(|ch| {
                ((dst_pm[ch] + cov * (blended_pm[ch] - dst_pm[ch])).clamp(0.0, 1.0) * 255.0).round()
                    as u8
            })
        };
        let rgba = render_texture_rgba(wgpu::Color::BLACK, &mut |painter| {
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                &Paint::fill(destination),
            );
            painter.draw_circle(
                Point::new(64.0, 64.0),
                22.0,
                &Paint::fill(source)
                    .with_blend_mode(mode)
                    .with_mask_filter(filter),
            );
        });
        for (label, (x, y), want) in [
            ("centre", (64, 64), expected_at(cov_center)),
            ("fringe", (42, 64), expected_at(cov_fringe)),
            ("tile corner", (31, 31), dst_u8),
            ("far corner", (4, 4), dst_u8),
        ] {
            let got = pixel_at(&rgba, SIZE, x, y);
            let ok = got.iter().zip(want).all(|(&g, w)| g.abs_diff(w) <= 4);
            assert!(
                ok,
                "circle {mode:?} at {label} ({x}, {y}): expected {want:?} (+/-4), got {got:?}"
            );
        }
    }

    // 3. Verify the remaining 4 shapes (`rect`, `rrect`, `rsuperellipse`,
    //    `oval`) also blur and preserve exterior destination under `Clear`,
    //    `Src`, `Plus`, and `Multiply`.
    for mode in [
        flui_painting::paint::BlendMode::Clear,
        flui_painting::paint::BlendMode::Src,
        flui_painting::paint::BlendMode::Plus,
        flui_painting::paint::BlendMode::Multiply,
    ] {
        let full_blend = premul(source.blend(destination, mode));
        let full_u8: [u8; 4] =
            std::array::from_fn(|ch| (full_blend[ch].clamp(0.0, 1.0) * 255.0).round() as u8);
        for (shape_name, draw_shape, fringe_pt) in [
            ("rect", draw_rect_fn, (36_u32, 64_u32)),
            ("rrect", draw_rrect_fn, (36, 64)),
            ("rsuperellipse", draw_rse_fn, (36, 64)),
            ("oval", draw_oval_fn, (32, 64)),
        ] {
            let _ = (rrect, rse, oval_rect, box_rect);
            let rgba = render_texture_rgba(wgpu::Color::BLACK, &mut |painter| {
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                    &Paint::fill(destination),
                );
                draw_shape(
                    painter,
                    &Paint::fill(source)
                        .with_blend_mode(mode)
                        .with_mask_filter(filter),
                );
            });
            let centre_px = pixel_at(&rgba, SIZE, 64, 64);
            let fringe_px = pixel_at(&rgba, SIZE, fringe_pt.0, fringe_pt.1);
            let far_px = pixel_at(&rgba, SIZE, 4, 4);
            assert!(
                centre_px
                    .iter()
                    .zip(full_u8)
                    .all(|(&g, w)| g.abs_diff(w) <= 4),
                "{shape_name} {mode:?} centre: expected {full_u8:?}, got {centre_px:?}"
            );
            assert_eq!(
                far_px, dst_u8,
                "{shape_name} {mode:?} outside halo must stay {dst_u8:?}"
            );
            // On the edge (`cov ~= 0.5`), the blurred pixel lies strictly
            // between `dst_u8` and `full_u8` on at least one channel.
            assert!(
                fringe_px != dst_u8 && fringe_px != full_u8,
                "{shape_name} {mode:?} fringe {fringe_pt:?} must be feathered, got {fringe_px:?} \
                 (dst {dst_u8:?}, full {full_u8:?})"
            );
        }
    }
}
