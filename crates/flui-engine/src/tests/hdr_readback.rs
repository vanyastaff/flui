//! GPU readback and wide-gamut precision tests for Display P3, `LinearRgba`,
//! and `Rgba16Float` headless capture.

use flui_foundation::geometry::{Offset, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Paint, Shader},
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
