//! GPU readback and wide-gamut precision tests for Display P3, `LinearRgba`,
//! and `Rgba16Float` headless capture.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, ClipOp, Paint, Shader},
    styling::{Color, LinearRgba},
};

#[test]
fn display_p3_linear_rgba_and_rgba16f_capture_preserve_precision() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let srgb_orange = Color::from_rgba_f32_array([0.9, 0.45, 0.15, 1.0]);
    let p3 = srgb_orange.to_display_p3();
    let round_trip = Color::from_display_p3(p3[0], p3[1], p3[2], p3[3]);
    assert!((round_trip.red_f32() - srgb_orange.red_f32()).abs() < 1e-4);
    assert!((round_trip.green_f32() - srgb_orange.green_f32()).abs() < 1e-4);
    assert!((round_trip.blue_f32() - srgb_orange.blue_f32()).abs() < 1e-4);

    // Pure Display P3 red (1, 0, 0) exceeds sRGB red (`r > 1.0`, `g < 0.0` in linear sRGB).
    let p3_primary_red = LinearRgba::from_display_p3(1.0, 0.0, 0.0, 1.0);
    let [lr, lg, _lb, la] = p3_primary_red.to_linear_rgba();
    assert!(lr > 1.09 && lg < -0.04 && (la - 1.0).abs() < 1e-6);

    // Super-white HDR highlight (`linear = 4.0`) rolls off cleanly under `tone_map_to_sdr`.
    let specular = LinearRgba::from_linear_rgba(4.0, 2.0, 1.0, 1.0);
    let mapped = specular.tone_map_to_sdr(1.0);
    assert!((mapped.red_f32() - 1.0).abs() < 1e-5);
    assert!(mapped.green_f32() < mapped.red_f32() && mapped.blue_f32() < mapped.green_f32());

    // `HeadlessRenderer::render_scene_rgba16f` preserves sub-8-bit gradient precision.
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 4.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(32.0, 0.0),
            vec![Color::rgb(0, 0, 0), Color::rgb(2, 2, 2)],
        )),
    );
    builder.add_picture(canvas.finish());

    let hdr_pixels = renderer
        .render_scene_rgba16f(&builder.build(), (32, 4))
        .expect("Rgba16Float capture succeeds");
    assert_eq!(hdr_pixels.len(), 32 * 4);
    let p_a = hdr_pixels[5][0];
    let p_b = hdr_pixels[12][0];
    let p_c = hdr_pixels[24][0];
    assert!(
        p_a > 0.0 && p_b > p_a && p_c > p_b && p_c < (2.5 / 255.0),
        "Rgba16Float ramp preserves sub-LSB monotonic float steps: {p_a} < {p_b} < {p_c}"
    );
}

#[test]
fn rgba16f_plus_blend_under_antialias_clip_preserves_hdr_sum_above_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let backdrop = Color::rgba(192, 128, 64, 255);
    let foreground = Color::rgba(192, 200, 64, 255);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(backdrop),
    );
    canvas.save();
    canvas.clip_rrect_with(
        RRect::from_rect_circular(Rect::from_xywh(2.0, 2.0, 12.0, 12.0), 3.0),
        ClipOp::Intersect,
        Clip::AntiAlias,
    );
    canvas.save_layer(
        Some(Rect::from_xywh(2.0, 2.0, 12.0, 12.0)),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Plus),
    );
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(foreground),
    );
    canvas.restore();
    canvas.restore();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    let hdr = renderer
        .render_scene_rgba16f(&scene, (16, 16))
        .expect("Rgba16Float Plus under AA clip renders");
    let center = hdr[(8 * 16 + 8) as usize];
    let outside = hdr[0];

    let expected_r = 384.0_f32 / 255.0;
    let expected_g = 328.0_f32 / 255.0;
    let expected_b = 128.0_f32 / 255.0;
    assert!(
        (center[0] - expected_r).abs() < 1e-3
            && (center[1] - expected_g).abs() < 1e-3
            && (center[2] - expected_b).abs() < 1e-3
            && (center[3] - 1.0).abs() < 1e-3,
        "HDR Plus under AA clip must preserve unclamped RGB > 1.0: got {center:?}, expected [{expected_r}, {expected_g}, {expected_b}, 1.0]"
    );
    assert!(
        (outside[0] - 192.0 / 255.0).abs() < 1e-3
            && (outside[1] - 128.0 / 255.0).abs() < 1e-3
            && (outside[2] - 64.0 / 255.0).abs() < 1e-3
            && (outside[3] - 1.0).abs() < 1e-3,
        "outside AA clip must keep backdrop untouched: {outside:?}"
    );

    let sdr = renderer
        .render_scene(&scene, (16, 16))
        .expect("SDR Plus under AA clip renders");
    let sdr_idx = (8 * 16 + 8) * 4;
    assert_eq!(sdr[sdr_idx], 255);
    assert_eq!(sdr[sdr_idx + 1], 255);
    assert!(sdr[sdr_idx + 2].abs_diff(128) <= 1);
    assert_eq!(sdr[sdr_idx + 3], 255);
}

#[test]
fn rgba16f_erode_image_filter_preserves_hdr_channels_above_one_and_shrinks_at_decal_edge() {
    use flui_painting::paint::ImageFilter;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let mut builder = SceneBuilder::new();
    let mut backdrop_cv = Canvas::new();
    backdrop_cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    builder.add_picture(backdrop_cv.finish());
    builder.push_image_filter(ImageFilter::erode(2.0));
    let mut canvas = Canvas::new();
    // Build a 12x12 HDR source patch at `(2..14, 2..14)` with RGB > 1.0 via `BlendMode::Plus`.
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(Color::rgba(192, 160, 64, 255)),
    );
    canvas.draw_rect(
        Rect::from_xywh(2.0, 2.0, 12.0, 12.0),
        &Paint::fill(Color::rgba(192, 160, 64, 255)).with_blend_mode(BlendMode::Plus),
    );
    builder.add_picture(canvas.finish());
    builder.pop();
    let scene = builder.build();

    let hdr = renderer
        .render_scene_rgba16f(&scene, (16, 16))
        .expect("Rgba16Float erode filter renders");
    let center = hdr[(8 * 16 + 8) as usize];
    let eroded_border = hdr[(8 * 16 + 2) as usize];

    let expected_r = 384.0_f32 / 255.0;
    let expected_g = 320.0_f32 / 255.0;
    let expected_b = 128.0_f32 / 255.0;
    assert!(
        (center[0] - expected_r).abs() < 5e-3
            && (center[1] - expected_g).abs() < 5e-3
            && (center[2] - expected_b).abs() < 5e-3
            && (center[3] - 1.0).abs() < 5e-3,
        "Rgba16Float erode must preserve interior HDR RGB > 1.0 without clamping to 1.0: got {center:?}"
    );
    assert!(
        eroded_border[0] < 1e-3 && eroded_border[1] < 1e-3 && eroded_border[2] < 1e-3,
        "erode radius 2 must shrink 2px border against transparent decal edge over black backdrop: got {eroded_border:?}"
    );
}
