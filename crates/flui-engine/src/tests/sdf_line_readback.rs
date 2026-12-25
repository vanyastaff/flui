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

use crate::{device::encoder::GpuWork, painter::FramePainter};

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

    let gpu = capture.counters().gpu;
    assert_eq!(
        gpu,
        GpuWork::default()
            .render_passes(1)
            .pipeline_binds(1)
            .bind_group_binds(1)
            .draws(1)
            .bind_group_creations(1)
            .uploaded_bytes(gpu.uploaded_bytes),
        "background rect + all 7 SDF lines (AA, aliased, Butt, Square, Round, hairlines) must coalesce into 1 draw"
    );

    // Diagonal AA fringe check across `x in 46..50`: the AA line produces smoothstep mid-gray
    // coverage (`5..=250`) while the `anti_alias: false` twin produces 0 partial pixels (`1..=254`).
    let mut partial_count = 0;
    let mut aliased_partial = 0;
    let mut aliased_black = 0;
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
            } else if lum == 0 {
                aliased_black += 1;
            }
        }
    }
    assert!(
        partial_count >= 4 && aliased_partial == 0 && aliased_black >= 4,
        "AA diagonal must anti-alias (got {partial_count}) while aliased twin paints opaque black ({aliased_black}) with 0 partial pixels ({aliased_partial})"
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
    assert_eq!(pixel_at(&bytes, 96, 75, 107), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 75, 109), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 75, 110), [255, 255, 255, 255]);

    // Anisotropic `scale(4.0, 0.125)` hairline with `StrokeCap::Square` from device `x = 40` to `80`:
    // cap extends 0.5 device px (not 16 device px); partial-damage removal is also pinned in `damage_readback`.
    let mut cap_c = Canvas::new();
    cap_c.draw_rect(
        Rect::from_xywh(0.0, 0.0, 112.0, 40.0),
        &Paint::fill(Color::WHITE),
    );
    cap_c.save();
    cap_c.scale(4.0, 0.125);
    cap_c.draw_line(
        Point::new(10.0, 164.0),
        Point::new(20.0, 164.0),
        &Paint::stroke(Color::BLACK, 0.0).with_stroke_cap(StrokeCap::Square),
    );
    cap_c.restore();
    let mut cap_b = SceneBuilder::new();
    cap_b.add_picture(cap_c.finish());
    let f1 = renderer
        .render_scene(&cap_b.build(), (112, 40))
        .expect("render anisotropic square-cap hairline");
    assert!(
        pixel_at(&f1, 112, 60, 20)[0] < 80,
        "square-cap hairline must paint at center (60, 20)"
    );
    assert_eq!(
        pixel_at(&f1, 112, 30, 20),
        [255, 255, 255, 255],
        "anisotropic square-cap hairline must not extend 16 device px to x=30"
    );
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

    // 2. Rollback under the SAME `ClipRRect` as a preceding `draw_image` (extending an
    //    existing `DrawRun::CachedImage` range) AND under a fresh `ClipRRect` (interning a new
    //    `ClipTable` entry), plus overflow when `ClipTable` is full (`MAX_SEGMENT_CLIPS`).
    let ulp_boundary = (2.0_f64).powi(57) - 16.0;
    {
        let domain = std::sync::Arc::clone(renderer.context().domain());
        let mut p = FramePainter::with_domain(domain, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
        let mut segment = Box::new(crate::record::command_ir::DrawSegment::default());
        let mut order = Vec::new();
        let mut pool = crate::record::batches::SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = crate::record::batches::RecordTarget {
            segment: &mut segment,
            order: &mut order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let mut state = crate::record::state_stack::GpuStateStack::new();

        let shared_clip = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), 8.0);
        state.save();
        state.clip_rrect(shared_clip, (64, 64), false);
        crate::record::batches::DrawBatcher::draw_image(
            &mut target,
            &state,
            p.resources_mut().texture_cache_and_memory_mut(),
            &icon_img,
            Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
            flui_painting::paint::BlendMode::SrcOver,
        );
        let clip_len_after_icon = target.segment.clip_table.len();
        let runs_len_after_icon = target.segment.runs.len();
        assert_eq!(target.segment.cached_images.len(), 1);

        // Same clip chain: Tile 0 merges into `runs[0]` (`0..2`), then Tile 1 stalls and must
        // restore `runs[0]`'s end back to `0..1`!
        state.save();
        state.translate(flui_foundation::geometry::Offset::new(-ulp_boundary, 0.0));
        crate::record::batches::DrawBatcher::draw_image_repeat(
            &mut target,
            &state,
            p.resources_mut().texture_cache_and_memory_mut(),
            &tile_img,
            Rect::from_ltrb(ulp_boundary, 0.0, (2.0_f64).powi(57) + 32.0, 16.0),
            ImageRepeat::RepeatX,
            flui_painting::paint::BlendMode::SrcOver,
        );
        state.restore();
        assert_eq!(target.segment.cached_images.len(), 1);
        assert_eq!(target.segment.runs.len(), runs_len_after_icon);
        assert!(
            matches!(
                &target.segment.runs[0].kind,
                crate::record::command_ir::DrawRun::CachedImage(r) if r == &(0..1)
            ),
            "merged CachedImage run end must restore to 0..1 after rollback"
        );
        state.restore();

        // Fresh clip entry: failing repeat must truncate the newly interned clip out of `clip_table`.
        state.save();
        state.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(2.0, 2.0, 60.0, 60.0), 12.0),
            (64, 64),
            false,
        );
        state.translate(flui_foundation::geometry::Offset::new(-ulp_boundary, 0.0));
        crate::record::batches::DrawBatcher::draw_image_repeat(
            &mut target,
            &state,
            p.resources_mut().texture_cache_and_memory_mut(),
            &tile_img,
            Rect::from_ltrb(ulp_boundary, 0.0, (2.0_f64).powi(57) + 32.0, 16.0),
            ImageRepeat::RepeatX,
            flui_painting::paint::BlendMode::SrcOver,
        );
        state.restore();
        assert_eq!(
            target.segment.clip_table.len(),
            clip_len_after_icon,
            "rolled-back repeat must remove its newly interned clip_table entry"
        );
    }

    // Full clip table (a distinct rounded clip in every entry but that of no clip) followed
    // by one clip more and a stalling repeat: must seal before checkpointing and never panic in `visit_scissors`!
    let mut full_clip_canvas = Canvas::new();
    full_clip_canvas.draw_image(icon_img, Rect::from_xywh(8.0, 8.0, 16.0, 16.0), None);
    for i in 1..crate::record::clip_table::MAX_SEGMENT_CLIPS as u32 {
        full_clip_canvas.save();
        full_clip_canvas.clip_rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            f64::from(i) * 0.15,
        ));
        full_clip_canvas.draw_rect(
            Rect::from_xywh(40.0, 40.0, 4.0, 4.0),
            &Paint::fill(Color::rgb(10, 20, 30)),
        );
        full_clip_canvas.restore();
    }
    full_clip_canvas.save();
    full_clip_canvas.clip_rrect(RRect::from_rect_circular(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        25.0,
    ));
    full_clip_canvas.translate(-ulp_boundary, 0.0);
    full_clip_canvas.draw_image_repeat(
        tile_img,
        Rect::from_ltrb(ulp_boundary, 0.0, (2.0_f64).powi(57) + 32.0, 16.0),
        ImageRepeat::RepeatX,
        None,
    );
    full_clip_canvas.restore();
    let mut stall_builder = SceneBuilder::new();
    stall_builder.add_picture(full_clip_canvas.finish());
    let stall_bytes = renderer
        .render_scene(&stall_builder.build(), (64, 64))
        .expect("rolled-back repeat on full clip table must not panic or drop preceding draws");
    assert_eq!(pixel_at(&stall_bytes, 64, 14, 14), [20, 180, 255, 255]);
    assert_eq!(pixel_at(&stall_bytes, 64, 4, 4), [255, 255, 255, 255]);
}
