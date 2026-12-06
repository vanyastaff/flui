//! GPU readback and `GpuWork` tests for 2D pipeline primitives:
//! 1. Separable 4x4 Mitchell-Netravali bicubic resampling (`CubicResampler`, `ImageSampling::Cubic`).
//! 2. Analytical single-pass `BoxShadow { inset: true }` (`Rect`, `RRect`, `Circle`) and `analytic_shadow_rrect`.
//! 3. First-class `RSuperellipse` (`Canvas::draw_rsuperellipse`, `Path::from_rsuperellipse`).
//! 4. Inline `ImageRepeat` tile batching in `DrawSegment` without splitting `RenderPass` or shared-atlas draws.
//! 5. `dash_pattern` across stroked primitive shapes (`Rect`, `Circle`, `RRect`).
//! 6. Analytic SDF anti-aliased `Canvas::draw_line` (`Butt`, `Square`, `Round`, hairline) batched in `rect_batch`.

use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius, Rect};
use flui_layer::{
    BackdropFilterLayer, DamageRegion, FullReason, Layer, LayerTree, PictureLayer, SceneBuilder,
};
use flui_painting::{
    BoxShape, Canvas,
    paint::{
        BlendMode, CubicResampler, DashPattern, Image, ImageFilter, ImageRepeat, ImageSampling,
        ImageTransform, Paint, Path, StrokeCap,
    },
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, DecorationPaintOptions,
    },
};

use crate::{frame::encoder::GpuWork, painter::FramePainter};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

fn mitchell_1d(x: f32, b: f32, c: f32) -> f32 {
    let ax = x.abs();
    let ax2 = ax * ax;
    let ax3 = ax2 * ax;
    if ax < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * ax3 + (-18.0 + 12.0 * b + 6.0 * c) * ax2 + (6.0 - 2.0 * b))
            / 6.0
    } else if ax < 2.0 {
        ((-b - 6.0 * c) * ax3
            + (6.0 * b + 30.0 * c) * ax2
            + (-12.0 * b - 48.0 * c) * ax
            + (8.0 * b + 24.0 * c))
            / 6.0
    } else {
        0.0
    }
}

fn cpu_bicubic_sample_clamp(
    src_rgba: &[u8],
    w: i32,
    h: i32,
    src_x: f32,
    src_y: f32,
    resampler: CubicResampler,
) -> [u8; 4] {
    let coord_x = src_x - 0.5;
    let coord_y = src_y - 0.5;
    let base_x = coord_x.floor() as i32;
    let base_y = coord_y.floor() as i32;
    let fx = coord_x - coord_x.floor();
    let fy = coord_y - coord_y.floor();
    let b = resampler.b();
    let c = resampler.c();
    let wx = [
        mitchell_1d(1.0 + fx, b, c),
        mitchell_1d(fx, b, c),
        mitchell_1d(1.0 - fx, b, c),
        mitchell_1d(2.0 - fx, b, c),
    ];
    let wy = [
        mitchell_1d(1.0 + fy, b, c),
        mitchell_1d(fy, b, c),
        mitchell_1d(1.0 - fy, b, c),
        mitchell_1d(2.0 - fy, b, c),
    ];

    let mut acc = [0.0_f32; 4];
    for row in 0..4_i32 {
        let ty = (base_y + row - 1).clamp(0, h - 1) as usize;
        for col in 0..4_i32 {
            let tx = (base_x + col - 1).clamp(0, w - 1) as usize;
            let idx = (ty * (w as usize) + tx) * 4;
            let weight = wx[col as usize] * wy[row as usize];
            for ch in 0..4 {
                acc[ch] += f32::from(src_rgba[idx + ch]) / 255.0 * weight;
            }
        }
    }
    acc.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[test]
fn cubic_resampler_mitchell_and_catmull_rom_match_cpu_bicubic_oracle() {
    assert!(CubicResampler::try_new(f32::NAN, 0.5).is_none());
    assert!(CubicResampler::try_new(0.0, f32::INFINITY).is_none());
    assert_eq!(ImageSampling::MITCHELL.reach(), 2.0);
    assert_eq!(ImageSampling::CATMULL_ROM.reach(), 2.0);

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // High-contrast 8x8 test pattern: opaque grayscale impulse column at x = 4 (value 220)
    // over a dark-mid background (value 40) so negative Catmull-Rom lobes and Mitchell
    // peak-smoothing are both clearly observable without saturating [0, 255].
    let (src_w, src_h) = (8_u32, 8_u32);
    let mut src_data = Vec::with_capacity((src_w * src_h * 4) as usize);
    for _y in 0..src_h {
        for x in 0..src_w {
            let lum = if x == 4 { 220_u8 } else { 40_u8 };
            src_data.extend_from_slice(&[lum, lum, lum, 255]);
        }
    }
    let src_img = Image::from_rgba8(src_w, src_h, src_data.clone());

    let render_with_sampling = |sampling: ImageSampling| -> Vec<u8> {
        let mut builder = SceneBuilder::new();
        builder.push_image_filter(ImageFilter::Transform {
            transform: ImageTransform::try_scale_about(Point::ORIGIN, 4.0, 4.0)
                .expect("valid 4x scale"),
            sampling,
        });
        let mut canvas = Canvas::new();
        canvas.draw_image(
            src_img.clone(),
            Rect::from_xywh(0.0, 0.0, f64::from(src_w), f64::from(src_h)),
            None,
        );
        builder.add_picture(canvas.finish());
        builder.pop();
        renderer
            .render_scene(&builder.build(), (32, 32))
            .expect("render resampled scene")
    };

    let catmull_bytes = render_with_sampling(ImageSampling::CATMULL_ROM);
    let mitchell_bytes = render_with_sampling(ImageSampling::MITCHELL);
    let linear_bytes = render_with_sampling(ImageSampling::Linear);

    for out_x in 4..28_u32 {
        let src_x = (out_x as f32 + 0.5) * 0.25;
        let src_y = (16.0_f32 + 0.5) * 0.25;
        let expected_catmull = cpu_bicubic_sample_clamp(
            &src_data,
            src_w as i32,
            src_h as i32,
            src_x,
            src_y,
            CubicResampler::CATMULL_ROM,
        );
        let expected_mitchell = cpu_bicubic_sample_clamp(
            &src_data,
            src_w as i32,
            src_h as i32,
            src_x,
            src_y,
            CubicResampler::MITCHELL,
        );
        let got_catmull = pixel_at(&catmull_bytes, 32, out_x, 16);
        let got_mitchell = pixel_at(&mitchell_bytes, 32, out_x, 16);
        assert!(
            got_catmull[0].abs_diff(expected_catmull[0]) <= 2,
            "Catmull-Rom mismatch at x={out_x}: got={got_catmull:?}, expected={expected_catmull:?}"
        );
        assert!(
            got_mitchell[0].abs_diff(expected_mitchell[0]) <= 2,
            "Mitchell mismatch at x={out_x}: got={got_mitchell:?}, expected={expected_mitchell:?}"
        );
    }

    // Catmull-Rom preserves higher peak contrast than Mitchell (`w(0) = 1.0` vs `8/9`)
    // and produces negative-lobe undershoot below the 40 baseline beside the impulse.
    let peak_catmull = pixel_at(&catmull_bytes, 32, 18, 16)[0];
    let peak_mitchell = pixel_at(&mitchell_bytes, 32, 18, 16)[0];
    assert!(
        peak_catmull > peak_mitchell + 10,
        "Catmull-Rom peak ({peak_catmull}) must exceed smoothed Mitchell peak ({peak_mitchell})"
    );
    let min_catmull = (8..28_u32)
        .map(|x| pixel_at(&catmull_bytes, 32, x, 16)[0])
        .min()
        .unwrap();
    let min_linear = (8..28_u32)
        .map(|x| pixel_at(&linear_bytes, 32, x, 16)[0])
        .min()
        .unwrap();
    assert!(
        min_catmull < 36 && min_linear >= 39,
        "Catmull-Rom negative lobe ({min_catmull}) must undershoot linear ({min_linear})"
    );

    // Verify `BackdropFilterLayer` also executes `ImageSampling::Cubic`.
    let mut bg = Canvas::new();
    bg.draw_image(src_img, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(bg.finish())));
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::Transform {
                transform: ImageTransform::try_scale_about(Point::ORIGIN, 4.0, 4.0)
                    .expect("valid 4x scale"),
                sampling: ImageSampling::MITCHELL,
            },
            BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        )),
    );
    let bd_bytes = renderer
        .render_layer_tree(&tree, (32, 32))
        .expect("render cubic backdrop filter");
    assert!(
        pixel_at(&bd_bytes, 32, 18, 16)[0].abs_diff(peak_mitchell) <= 3,
        "backdrop cubic peak should match image-filter cubic peak"
    );
}

#[test]
fn inset_box_shadow_renders_analytical_inner_penumbra_and_batches_in_single_pass() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // Verify borderless rounded-rect inset shadow executes in 1 render pass (0 offscreen blur FBOs).
    let single_pass_dec = BoxDecoration::<f64>::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(16.0)))
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(0, 0, 0, 220),
            offset: Offset::new(10.0, 10.0),
            blur_radius: 10.0,
            spread_radius: 2.0,
            inset: true,
        }]));
    let mut sp_canvas = Canvas::new();
    single_pass_dec.paint(
        &mut sp_canvas,
        Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
        DecorationPaintOptions::default(),
    );
    let mut sp_builder = SceneBuilder::new();
    sp_builder.add_picture(sp_canvas.finish());
    let mut sp_capture = renderer.retained_capture((96, 96)).expect("capture");
    sp_capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    sp_capture
        .render_scene(&sp_builder.build())
        .expect("render single-pass inset shadow");
    assert_eq!(
        sp_capture.counters().gpu.render_passes,
        1,
        "analytical inset shadow must execute inside the single main render pass"
    );

    // Now verify full CSS stacking order with a solid border (`background < inset shadow < border`).
    let decoration = BoxDecoration::<f64>::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(16.0)))
        .set_border(Some(Border::all(BorderSide::new(
            Color::rgb(0, 120, 255),
            4.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(0, 0, 0, 220),
            offset: Offset::new(10.0, 10.0),
            blur_radius: 10.0,
            spread_radius: 2.0,
            inset: true,
        }]));

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    decoration.paint(
        &mut canvas,
        Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
        DecorationPaintOptions::default(),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let bytes = renderer
        .render_scene(&builder.build(), (96, 96))
        .expect("render bordered inset shadow");

    // 1. Outside rounded top-left corner `(18, 18)` remains pure green background (zero bleed).
    let outside_corner = pixel_at(&bytes, 96, 18, 18);
    assert!(
        outside_corner[0] < 5 && outside_corner[1] > 250 && outside_corner[2] < 5,
        "inset shadow bled outside rounded corner: {outside_corner:?}"
    );

    // 2. Border `(48, 18)` paints ABOVE the inset shadow (`(0, 120, 255)`).
    let on_border = pixel_at(&bytes, 96, 48, 18);
    assert!(
        on_border[0] < 15 && (110..=130).contains(&on_border[1]) && on_border[2] > 240,
        "border must paint above inset shadow: {on_border:?}"
    );

    // 3. Inside top edge `(48, 22)` is darkened by the (+10, +10) inset shadow, while
    //    inside bottom edge `(48, 74)` remains near-white.
    let inner_top = pixel_at(&bytes, 96, 48, 22);
    let inner_bottom = pixel_at(&bytes, 96, 48, 74);
    assert!(
        inner_top[0] < 130,
        "expected dark inner shadow near top edge, got {inner_top:?}"
    );
    assert!(
        inner_bottom[0] > 235,
        "expected unshadowed white near bottom edge, got {inner_bottom:?}"
    );

    // 4. Crisp (`sigma == 0`) CSG inset shadow and `BoxShape::Circle` inset shadow.
    let circle_dec = BoxDecoration::<f64>::with_color(Color::WHITE)
        .set_shape(BoxShape::Circle)
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(200, 0, 0, 255),
            offset: Offset::new(8.0, 0.0),
            blur_radius: 0.0,
            spread_radius: 0.0,
            inset: true,
        }]));
    let mut c2 = Canvas::new();
    c2.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    circle_dec.paint(
        &mut c2,
        Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
        DecorationPaintOptions::default(),
    );
    let mut b2 = SceneBuilder::new();
    b2.add_picture(c2.finish());
    let circle_bytes = renderer
        .render_scene(&b2.build(), (64, 64))
        .expect("render crisp circle inset shadow");
    // Left crescent `(12, 32)` is pure red `(200, 0, 0)`, center `(32, 32)` is pure white.
    let left_crescent = pixel_at(&circle_bytes, 64, 12, 32);
    let circle_center = pixel_at(&circle_bytes, 64, 32, 32);
    assert!(
        (195..=205).contains(&left_crescent[0]) && left_crescent[1] < 5,
        "crisp circle inset crescent={left_crescent:?}"
    );
    assert!(
        circle_center[0] > 250 && circle_center[1] > 250 && circle_center[2] > 250,
        "crisp circle center={circle_center:?}"
    );

    // 5. `Canvas::draw_shadow` routes `Rect`, circular `Oval`, and `RSuperellipse` paths
    //    through the 1-instance analytical shadow batch (`draws == 1`).
    let mut c3 = Canvas::new();
    c3.draw_shadow(
        &Path::rectangle(Rect::from_xywh(8.0, 8.0, 20.0, 20.0)),
        Color::BLACK,
        6.0,
    );
    c3.draw_shadow(
        &Path::oval(Rect::from_xywh(36.0, 8.0, 20.0, 20.0)),
        Color::BLACK,
        6.0,
    );
    c3.draw_shadow(
        &Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(8.0, 36.0, 24.0, 24.0),
            Radius::circular(8.0),
        )),
        Color::BLACK,
        6.0,
    );
    let mut b3 = SceneBuilder::new();
    b3.add_picture(c3.finish());
    let mut cap3 = renderer.retained_capture((64, 64)).expect("capture");
    cap3.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    cap3.render_scene(&b3.build())
        .expect("render analytic shadows");
    assert_eq!(
        cap3.counters().gpu,
        GpuWork {
            render_passes: 1,
            pipeline_binds: 1,
            bind_group_binds: 1,
            draws: 1,
            texture_copies: 0,
            clip_masks: 0,
        },
        "Rect, Circle, and RSuperellipse drop shadows must batch into 1 analytical ShadowInstance draw"
    );
}

#[test]
fn rsuperellipse_instanced_sdf_matches_cpu_path_and_exceeds_inscribed_rrect() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let outer = Rect::from_xywh(16.0, 16.0, 64.0, 64.0);
    let rse = RSuperellipse::from_rect_and_radius(outer, Radius::circular(28.0));
    let rrect = RRect::from_rect_circular(outer, 28.0);
    let rse_path = Path::from_rsuperellipse(rse);

    // At 45 degrees from the top-left corner center `(44, 44)`:
    // - Circular RRect boundary sits at `44 - 28 * 0.7071 = 24.20` (`(22.5, 22.5)` is OUTSIDE).
    // - Squircle (`n = 4`) boundary sits at `44 - 28 * 0.8409 = 20.45` (`(22.5, 22.5)` is INSIDE).
    let probe = Point::new(22.5, 22.5);
    assert!(
        rse_path.contains(probe),
        "CPU Path::from_rsuperellipse must contain squircle shoulder {probe:?}"
    );
    assert!(
        !rrect.contains(probe),
        "inscribed RRect must NOT contain squircle shoulder {probe:?}"
    );

    // Multiple filled squircles batch into 1 `RenderPass` and 1 GPU `draw` call.
    let mut canvas = Canvas::new();
    canvas.draw_rsuperellipse(rse, &Paint::fill(Color::rgb(255, 0, 0)));
    canvas.draw_rsuperellipse(
        RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
            Radius::circular(3.0),
        ),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer.retained_capture((96, 96)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("render squircles");
    let rse_bytes = capture.read_rgba().expect("read squircles rgba");
    assert_eq!(
        capture.counters().gpu.draws,
        1,
        "multiple SrcOver RSuperellipses must coalesce into 1 instanced draw"
    );

    let mut rrect_canvas = Canvas::new();
    rrect_canvas.draw_rrect(rrect, &Paint::fill(Color::rgb(255, 0, 0)));
    let mut rrect_builder = SceneBuilder::new();
    rrect_builder.add_picture(rrect_canvas.finish());
    let rrect_bytes = renderer
        .render_scene(&rrect_builder.build(), (96, 96))
        .expect("render rrect");

    // Cleared surface is opaque white `(255, 255, 255)`, fill is red `(255, 0, 0)`.
    // On `(22, 22)`, squircle covers the pixel (`green < 80`), while inscribed RRect leaves it white (`green == 255`).
    let rse_shoulder = pixel_at(&rse_bytes, 96, 22, 22);
    let rrect_shoulder = pixel_at(&rrect_bytes, 96, 22, 22);
    assert!(
        rse_shoulder[0] == 255 && rse_shoulder[1] < 80,
        "squircle SDF must cover shoulder pixel (22, 22): {rse_shoulder:?}"
    );
    assert_eq!(
        rrect_shoulder,
        [255, 255, 255, 255],
        "inscribed rrect must leave (22, 22) uncovered: {rrect_shoulder:?}"
    );
}

#[test]
fn tiled_image_repeat_batches_inline_with_shared_atlas_icon_in_single_pass() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let tile_img = Image::from_rgba8(16, 16, [255_u8, 40, 20, 255].repeat(16 * 16));
    let icon_img = Image::from_rgba8(16, 16, [20_u8, 180, 255, 255].repeat(16 * 16));

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 64.0),
        &Paint::fill(Color::rgb(20, 20, 20)),
    );
    // 3x2 = 6 repeat tiles + 1 standalone icon from the same `2048x2048` atlas page.
    canvas.draw_image_repeat(
        tile_img,
        Rect::from_xywh(8.0, 8.0, 48.0, 32.0),
        ImageRepeat::Repeat,
        None,
    );
    canvas.draw_image(icon_img, Rect::from_xywh(64.0, 8.0, 16.0, 16.0), None);
    let dl = canvas.finish();

    let mut builder = SceneBuilder::new();
    builder.add_picture(dl);
    let scene = builder.build();

    // Verify recording keeps everything in `current_segment` (`draw_order_len == 0`, no `publish()` split).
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
    assert_eq!(
        painter.draw_order_len(),
        0,
        "non-advanced ImageRepeat must stay inline in the active DrawSegment"
    );
    painter.finish_frame();

    let mut capture = renderer.retained_capture((96, 64)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&scene)
        .expect("render tiled image + icon");
    let bytes = capture.read_rgba().expect("read tiled image + icon rgba");
    let gpu = capture.counters().gpu;
    assert_eq!(gpu.render_passes, 1);
    assert_eq!(
        gpu.draws, 2,
        "1 background rect draw + 1 coalesced shared-atlas texture draw for 6 repeat tiles + 1 icon: {gpu:?}"
    );

    assert_eq!(pixel_at(&bytes, 96, 40, 30), [255, 40, 20, 255]);
    assert_eq!(pixel_at(&bytes, 96, 70, 14), [20, 180, 255, 255]);
}

#[test]
fn dashed_strokes_render_on_primitive_shapes() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut dashed = Paint::stroke(Color::rgb(255, 0, 0), 4.0).with_stroke_cap(StrokeCap::Butt);
    dashed.dash_pattern = Some(DashPattern::new(vec![10.0, 10.0], 0.0));

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 80.0, 80.0),
        &Paint::fill(Color::WHITE),
    );
    canvas.draw_rect(Rect::from_xywh(10.0, 10.0, 60.0, 60.0), &dashed);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let bytes = renderer
        .render_scene(&builder.build(), (80, 80))
        .expect("render dashed rect");

    // Along the top edge `y = 10`, `[10..20]` is inked red (`g == 0`), `[20..30]` is a gap (`g == 255`).
    let dash_on = pixel_at(&bytes, 80, 15, 10);
    let dash_gap = pixel_at(&bytes, 80, 25, 10);
    assert_eq!(dash_on, [255, 0, 0, 255], "dash_on={dash_on:?}");
    assert_eq!(dash_gap, [255, 255, 255, 255], "dash_gap={dash_gap:?}");
}

#[test]
fn analytic_sdf_lines_render_antialiased_diagonals_caps_and_batch_in_single_draw() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let mut canvas = Canvas::new();
    // Opaque white background rect + 4 undashed SrcOver lines coalesce into 1 `rect_batch` draw!
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::WHITE),
    );
    // Diagonal 4px black line: `(8, 12) -> (88, 52)`.
    canvas.draw_line(
        Point::new(8.0, 12.0),
        Point::new(88.0, 52.0),
        &Paint::stroke(Color::BLACK, 4.0).with_stroke_cap(StrokeCap::Round),
    );
    // Butt-cap line at `y = 68`: `(16, 68) -> (48, 68)` with width `8.0`.
    canvas.draw_line(
        Point::new(16.0, 68.0),
        Point::new(48.0, 68.0),
        &Paint::stroke(Color::rgb(255, 0, 0), 8.0).with_stroke_cap(StrokeCap::Butt),
    );
    // Round-cap line at `y = 82`: `(16, 82) -> (48, 82)` with width `8.0` (extends to `x = 52`).
    canvas.draw_line(
        Point::new(16.0, 82.0),
        Point::new(48.0, 82.0),
        &Paint::stroke(Color::rgb(0, 0, 255), 8.0).with_stroke_cap(StrokeCap::Round),
    );
    // Hairline (`stroke_width == 0.0`).
    canvas.draw_line(
        Point::new(64.0, 68.0),
        Point::new(88.0, 82.0),
        &Paint::stroke(Color::rgb(0, 160, 0), 0.0),
    );

    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer.retained_capture((96, 96)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("render analytic SDF lines");
    let bytes = capture.read_rgba().expect("read analytic SDF lines rgba");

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
        "white background rect + 4 undashed SrcOver lines must coalesce into 1 instanced SDF draw"
    );

    // Check vertical cross-section of diagonal black line at `x = 48` (centerline `y = 32`):
    // core is solid black (`< 15`), and at least one fringe pixel has partial AA coverage (`20..=235`).
    let core = pixel_at(&bytes, 96, 48, 32)[0];
    assert!(
        core < 15,
        "diagonal line centerline must be solid black, got {core}"
    );
    let has_aa_fringe = (28..=36_u32).any(|y| {
        let r = pixel_at(&bytes, 96, 48, y)[0];
        (20..=235).contains(&r)
    });
    assert!(
        has_aa_fringe,
        "diagonal SDF line must produce smooth anti-aliased fringe pixels"
    );

    // Verify `Butt` vs `Round` cap beyond endpoint `x = 48`: at `x = 50`:
    // - `Butt` cap (`y = 68`) leaves `(50, 68)` untouched white `[255, 255, 255, 255]`.
    // - `Round` cap (`y = 82`, radius = 4 -> reaches `x = 52`) inks `(50, 82)` blue!
    assert_eq!(
        pixel_at(&bytes, 96, 50, 68),
        [255, 255, 255, 255],
        "Butt cap must stop at x = 48"
    );
    let round_cap_px = pixel_at(&bytes, 96, 50, 82);
    assert!(
        round_cap_px[0] < 10 && round_cap_px[2] > 245,
        "Round cap must extend past x = 48: {round_cap_px:?}"
    );
}
