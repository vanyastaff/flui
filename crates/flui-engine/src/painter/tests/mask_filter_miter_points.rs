//! GPU readback and route tests for `MaskFilter`, `stroke_miter_limit`, and
//! `PointMode::Points` (ADR-0455, T7).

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
