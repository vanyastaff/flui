//! GPU readback and recording tests for analytic SDF `Canvas::draw_line`, stroked shape
//! `dash_pattern`, and inline `ImageRepeat` batching / rollback.

use std::f64::consts::PI;

use flui_foundation::geometry::{Point, RRect, Rect};
use flui_layer::{DamageRegion, FullReason, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{DashPattern, Image, ImageRepeat, Paint, StrokeCap},
    styling::Color,
};

use crate::{frame::encoder::GpuWork, painter::FramePainter};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn analytic_sdf_lines_render_butt_square_round_caps_and_anisotropic_hairlines() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 112.0),
        &Paint::fill(Color::WHITE),
    );
    // 1. Diagonal 4px AA black line `(8, 10) -> (88, 50)` + aliased twin `(8, 22) -> (88, 62)`.
    canvas.draw_line(
        Point::new(8.0, 10.0),
        Point::new(88.0, 50.0),
        &Paint::stroke(Color::BLACK, 4.0).with_stroke_cap(StrokeCap::Round),
    );
    canvas.draw_line(
        Point::new(8.0, 22.0),
        Point::new(88.0, 62.0),
        &Paint::stroke(Color::BLACK, 4.0)
            .with_stroke_cap(StrokeCap::Round)
            .with_anti_alias(false),
    );
    // 2. Butt-cap line at `y = 62`: `(16, 62) -> (48, 62)` with width `8.0` (ends at `x = 48`).
    canvas.draw_line(
        Point::new(16.0, 62.0),
        Point::new(48.0, 62.0),
        &Paint::stroke(Color::rgb(255, 0, 0), 8.0).with_stroke_cap(StrokeCap::Butt),
    );
    // 3. Square-cap line at `y = 76`: `(16, 76) -> (48, 76)` with width `8.0` (extends `[48..52, 72..80]`).
    canvas.draw_line(
        Point::new(16.0, 76.0),
        Point::new(48.0, 76.0),
        &Paint::stroke(Color::rgb(180, 0, 180), 8.0).with_stroke_cap(StrokeCap::Square),
    );
    // 4. Round-cap line at `y = 90`: `(16, 90) -> (48, 90)` with width `8.0` (semicircle `r = 4` around `(48, 90)`).
    canvas.draw_line(
        Point::new(16.0, 90.0),
        Point::new(48.0, 90.0),
        &Paint::stroke(Color::rgb(0, 0, 255), 8.0).with_stroke_cap(StrokeCap::Round),
    );
    // 5. 1x Hairline (`stroke_width == 0.0`) along `y = 102.5`: `(60, 102.5) -> (90, 102.5)`.
    canvas.draw_line(
        Point::new(60.0, 102.5),
        Point::new(90.0, 102.5),
        &Paint::stroke(Color::rgb(0, 160, 0), 0.0),
    );
    // 6. Anisotropic `scale(100.0, 1.0)` horizontal hairline (`ADR-0098 §6`): must still render 1 device px thick!
    canvas.save();
    canvas.scale(100.0, 1.0);
    canvas.draw_line(
        Point::new(0.60, 108.5),
        Point::new(0.90, 108.5),
        &Paint::stroke(Color::rgb(0, 120, 200), 0.0),
    );
    canvas.restore();

    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer.retained_capture((96, 112)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("render sdf lines");
    let bytes = capture.read_rgba().expect("read sdf lines rgba");

    assert_eq!(
        capture.counters().gpu,
        GpuWork {
            render_passes: 1,
            pipeline_binds: 1,
            bind_group_binds: 1,
            draws: 1,
            texture_copies: 0,
            clip_masks: 0,
        },
        "background rect + all 7 SDF lines (AA, aliased, Butt, Square, Round, hairlines) must coalesce into 1 draw"
    );

    // Diagonal AA fringe check across `x in 46..50`: the AA line produces smoothstep mid-gray
    // coverage (`5..=250`) while the `anti_alias: false` twin produces 0 partial pixels (`1..=254`).
    let mut partial_count = 0;
    let mut aliased_partial = 0;
    for x in 46..50_u32 {
        for y in 25..34_u32 {
            let lum = pixel_at(&bytes, 96, x, y)[0];
            if (5..=250).contains(&lum) {
                partial_count += 1;
            }
        }
        for y in 37..47_u32 {
            let lum = pixel_at(&bytes, 96, x, y)[0];
            if (1..=254).contains(&lum) {
                aliased_partial += 1;
            }
        }
    }
    assert!(
        partial_count >= 4 && aliased_partial == 0,
        "AA diagonal must anti-alias (got {partial_count}) while aliased twin stays binary (got {aliased_partial})"
    );

    // Cap checks past `x = 48`:
    // - `Butt` at `(50, 62)` is pure white.
    // - `Square` covers BOTH centerline `(50, 76)` AND outer cap corner `(51, 72)` (`center (51.5, 72.5)`).
    // - `Round` covers centerline `(50, 90)`, while outer cap corner `(51, 86)` (`hypot(3.5, 3.5) = 4.95 > 4.0`) stays white!
    assert_eq!(pixel_at(&bytes, 96, 50, 62), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 50, 76), [180, 0, 180, 255]);
    assert!(
        pixel_at(&bytes, 96, 51, 72)[1] < 120,
        "Square cap must fill outer corner (51, 72): {:?}",
        pixel_at(&bytes, 96, 51, 72)
    );
    assert_eq!(pixel_at(&bytes, 96, 50, 90), [0, 0, 255, 255]);
    assert_eq!(
        pixel_at(&bytes, 96, 51, 86),
        [255, 255, 255, 255],
        "Round cap must leave outer corner (51, 86) white (distinguishing Round from Square)"
    );

    // Hairline readbacks (`1x` at `y = 102` and anisotropic `scale(100, 1)` at `y = 108`).
    let hairline_1x = pixel_at(&bytes, 96, 75, 102);
    let hairline_aniso = pixel_at(&bytes, 96, 75, 108);
    assert!(
        hairline_1x[0] < 80 && hairline_1x[1] > 120,
        "1x hairline must paint at (75, 102): {hairline_1x:?}"
    );
    assert!(
        hairline_aniso[0] < 80 && hairline_aniso[2] > 160,
        "anisotropic scale(100, 1) horizontal hairline must stay 1 device px thick at (75, 108): {hairline_aniso:?}"
    );
    assert_eq!(pixel_at(&bytes, 96, 75, 106), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 75, 110), [255, 255, 255, 255]);
}

#[test]
fn dashed_strokes_render_across_rect_rrect_circle_oval_and_arc() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut dashed = Paint::stroke(Color::rgb(255, 0, 0), 4.0).with_stroke_cap(StrokeCap::Butt);
    dashed.dash_pattern = Some(DashPattern::new(vec![8.0, 10.0], 0.0));

    let mut solid_canvas = Canvas::new();
    let mut dashed_canvas = Canvas::new();
    for (c, p) in [
        (
            &mut solid_canvas,
            &Paint::stroke(Color::rgb(255, 0, 0), 4.0),
        ),
        (&mut dashed_canvas, &dashed),
    ] {
        c.draw_rect(
            Rect::from_xywh(0.0, 0.0, 160.0, 120.0),
            &Paint::fill(Color::WHITE),
        );
        c.draw_rect(Rect::from_xywh(8.0, 8.0, 40.0, 40.0), p);
        c.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(56.0, 8.0, 44.0, 40.0), 10.0),
            p,
        );
        c.draw_circle(Point::new(130.0, 28.0), 18.0, p);
        c.draw_oval(Rect::from_xywh(8.0, 64.0, 56.0, 40.0), p);
        c.draw_arc(
            Rect::from_xywh(80.0, 64.0, 56.0, 44.0),
            0.0,
            PI * 1.5,
            false,
            p,
        );
    }

    let render = |dl| {
        let mut b = SceneBuilder::new();
        b.add_picture(dl);
        renderer.render_scene(&b.build(), (160, 120)).unwrap()
    };
    let solid_bytes = render(solid_canvas.finish());
    let dashed_bytes = render(dashed_canvas.finish());

    // Every one of the 5 regions (`Rect`, `RRect`, `Circle`, `Oval`, `Arc`) must have both
    // red inked pixels AND fewer red pixels than its solid counterpart (proving gaps exist!).
    for (label, region) in [
        ("Rect", (6_u32..50, 6_u32..50)),
        ("RRect", (54..102, 6..50)),
        ("Circle", (110..150, 8..48)),
        ("Oval", (6..66, 62..106)),
        ("Arc", (78..138, 62..110)),
    ] {
        let count_red = |buf: &[u8]| {
            let mut n = 0_usize;
            for y in region.1.clone() {
                for x in region.0.clone() {
                    if pixel_at(buf, 160, x, y)[1] < 128 {
                        n += 1;
                    }
                }
            }
            n
        };
        let solid_red = count_red(&solid_bytes);
        let dashed_red = count_red(&dashed_bytes);
        assert!(
            dashed_red > 20 && dashed_red * 10 < solid_red * 8,
            "{label} dashed stroke must have both ink and gaps: dashed_red={dashed_red}, solid_red={solid_red}"
        );
    }
}

#[test]
fn inline_image_repeat_batches_in_single_pass_preserves_slivers_and_rolls_back_cleanly() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let tile_img = Image::from_rgba8(16, 16, [255_u8, 40, 20, 255].repeat(16 * 16));
    let icon_img = Image::from_rgba8(16, 16, [20_u8, 180, 255, 255].repeat(16 * 16));

    // 1. Sub-ULP trailing sliver (`48.0_f64.next_up()` = 3 full tiles + 1 sub-ULP sliver)
    //    must keep all 3 valid tiles and coalesce with a shared-atlas icon in 1 texture draw.
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 64.0),
        &Paint::fill(Color::rgb(20, 20, 20)),
    );
    canvas.draw_image_repeat(
        tile_img.clone(),
        Rect::from_ltrb(8.0, 8.0, (56.0_f64).next_up(), 40.0),
        ImageRepeat::Repeat,
        None,
    );
    canvas.draw_image(
        icon_img.clone(),
        Rect::from_xywh(64.0, 8.0, 16.0, 16.0),
        None,
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    let domain = std::sync::Arc::clone(renderer.context().domain());
    let mut painter = FramePainter::with_domain(domain, wgpu::TextureFormat::Rgba8Unorm, (96, 64));
    painter.begin_frame().expect("begin frame");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::walk::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record scene");
    }
    assert_eq!(painter.draw_order_len(), 0);
    painter.finish_frame();

    let mut capture = renderer.retained_capture((96, 64)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&scene)
        .expect("render tiled image + icon");
    let bytes = capture.read_rgba().expect("read rgba");
    assert_eq!(capture.counters().gpu.render_passes, 1);
    assert_eq!(capture.counters().gpu.draws, 2);
    assert_eq!(pixel_at(&bytes, 96, 40, 30), [255, 40, 20, 255]);
    assert_eq!(pixel_at(&bytes, 96, 70, 14), [20, 180, 255, 255]);

    // 2. A stalling `draw_image_repeat` that appends Tile 0 (`[2^57 - 16, 2^57]`, device `[0, 16]`)
    //    and then stalls on Tile 1 (`2^57 + 16 == 2^57` in IEEE-754 `f64`) while inside a
    //    `ClipRRect` must roll back Tile 0, its interned clip, and the extended `CachedImage` run!
    let mut stall_canvas = Canvas::new();
    stall_canvas.draw_image(icon_img, Rect::from_xywh(8.0, 8.0, 16.0, 16.0), None);
    stall_canvas.save();
    stall_canvas.clip_rrect(RRect::from_rect_circular(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        8.0,
    ));
    let ulp_boundary = (2.0_f64).powi(57) - 16.0;
    stall_canvas.translate(-ulp_boundary, 0.0);
    stall_canvas.draw_image_repeat(
        tile_img,
        Rect::from_ltrb(ulp_boundary, 0.0, (2.0_f64).powi(57) + 32.0, 16.0),
        ImageRepeat::RepeatX,
        None,
    );
    stall_canvas.restore();
    let mut stall_builder = SceneBuilder::new();
    stall_builder.add_picture(stall_canvas.finish());
    let stall_bytes = renderer
        .render_scene(&stall_builder.build(), (64, 64))
        .expect("rolled-back repeat must preserve preceding draw_image run");
    assert_eq!(pixel_at(&stall_bytes, 64, 14, 14), [20, 180, 255, 255]);
}
