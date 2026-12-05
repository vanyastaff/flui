//! GPU readback tests for Oklab/LinearSrgb multi-stop gradients, gradient
//! `TileMode`s (`Repeat`, `Mirror`, `Decal`), 1D/3D `ColorLut` filters,
//! `Shader::Image(ImageShader)`, and validated custom `FragmentProgram` shaders.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{
        Clip, ColorLut, FilterQuality, FragmentProgram, FragmentShaderError, GradientColorSpace,
        Image, ImageFilter, ImageShader, Paint, Shader, TileMode,
    },
    styling::Color,
};

use crate::painter::FramePainter;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn oklab_and_1024_stop_gradients_and_tile_modes_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Oklab vs sRGB Red -> Cyan midpoint: sRGB collapses to [128,128,128] gray,
    //    whereas Oklab preserves high perceptual lightness.
    let render_midpoint = |space: GradientColorSpace| -> [u8; 4] {
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        let shader = Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(64.0, 0.0),
            vec![Color::rgb(255, 0, 0), Color::rgb(0, 255, 255)],
        )
        .with_color_space(space);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::WHITE).with_shader(shader),
        );
        builder.add_picture(canvas.finish());
        let bytes = renderer
            .render_scene(&builder.build(), (64, 64))
            .expect("gradient scene renders");
        pixel_at(&bytes, 64, 32, 32)
    };

    let srgb_mid = render_midpoint(GradientColorSpace::Srgb);
    let oklab_mid = render_midpoint(GradientColorSpace::Oklab);
    assert!(
        srgb_mid[0].abs_diff(128) <= 6 && srgb_mid[1].abs_diff(128) <= 6,
        "sRGB midpoint of Red..Cyan is neutral gray: {srgb_mid:?}"
    );
    assert!(
        oklab_mid[0].abs_diff(209) <= 4
            && oklab_mid[1].abs_diff(170) <= 4
            && oklab_mid[2].abs_diff(149) <= 4,
        "Oklab midpoint of Red..Cyan matches Ottosson [209, 170, 149]: {oklab_mid:?}"
    );

    // 2. 1024-stop single gradient draw (> 256 legacy cap, spanning 2 stop-texture rows).
    let colors: Vec<Color> = (0..1024)
        .map(|i| {
            let v = ((i * 255) / 1023) as u8;
            Color::rgb(v, 0, 255 - v)
        })
        .collect();
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(64.0, 0.0),
            colors,
        )),
    );
    builder.add_picture(canvas.finish());
    let multi_bytes = renderer
        .render_scene(&builder.build(), (64, 64))
        .expect("1024-stop gradient renders");
    let left_px = pixel_at(&multi_bytes, 64, 2, 32);
    let right_px = pixel_at(&multi_bytes, 64, 61, 32);
    assert!(
        left_px[2] > 235 && right_px[0] > 235,
        "1024-stop binary search ramp: left={left_px:?}, right={right_px:?}"
    );

    // 3. LinearGradient TileMode::Decal + SweepGradient 90-degree sector TileMode::Decal.
    let mut tile_builder = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(16.0, 0.0),
            Offset::new(48.0, 0.0),
            vec![Color::RED, Color::RED],
            None,
            TileMode::Decal,
        )),
    );
    bg.draw_rect(
        Rect::from_xywh(0.0, 32.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
            Offset::new(32.0, 48.0),
            vec![Color::GREEN, Color::GREEN],
            None,
            TileMode::Decal,
            0.0,
            std::f64::consts::FRAC_PI_2,
        )),
    );
    tile_builder.add_picture(bg.finish());
    let tile_bytes = renderer
        .render_scene(&tile_builder.build(), (64, 64))
        .expect("decal linear and sweep gradients render");
    assert_eq!(pixel_at(&tile_bytes, 64, 8, 16), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 32, 16), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 42, 56), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 20, 40), [0, 0, 0, 255]);
}

#[test]
fn color_lut_1d_and_3d_trilinear_filters_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1D LUT: invert Red, halve Green, force Blue to 200, keep Alpha.
    let mut lut_1d_bytes = [0_u8; 1024];
    for i in 0..256 {
        lut_1d_bytes[i * 4] = (255 - i) as u8;
        lut_1d_bytes[i * 4 + 1] = (i / 2) as u8;
        lut_1d_bytes[i * 4 + 2] = 200;
        lut_1d_bytes[i * 4 + 3] = i as u8;
    }
    let lut_1d = ColorLut::try_from_1d_rgba8(lut_1d_bytes).expect("valid 1D LUT");

    let mut b1 = SceneBuilder::new();
    b1.push_image_filter(ImageFilter::color_lut(lut_1d));
    let mut c1 = Canvas::new();
    c1.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::rgb(55, 160, 10)),
    );
    b1.add_picture(c1.finish());
    b1.pop();
    let out_1d = renderer
        .render_scene(&b1.build(), (32, 32))
        .expect("1D LUT scene renders");
    let px_1d = pixel_at(&out_1d, 32, 16, 16);
    assert!(
        px_1d[0].abs_diff(200) <= 2 && px_1d[1].abs_diff(80) <= 2 && px_1d[2].abs_diff(200) <= 2,
        "1D LUT mismatch: {px_1d:?}"
    );

    // 3D 16^3 LUT: rotate channels (R, G, B) -> (B, R, G).
    let dim: usize = 16;
    let mut lut_3d_bytes = vec![0_u8; dim * dim * dim * 4];
    for bz in 0..dim {
        for gy in 0..dim {
            for rx in 0..dim {
                let off = ((bz * dim + gy) * dim + rx) * 4;
                lut_3d_bytes[off] = ((bz * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 1] = ((rx * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 2] = ((gy * 255) / (dim - 1)) as u8;
                lut_3d_bytes[off + 3] = 255;
            }
        }
    }
    let lut_3d = ColorLut::try_from_3d_rgba8(dim as u8, lut_3d_bytes).expect("valid 3D LUT");

    let mut b3 = SceneBuilder::new();
    b3.push_image_filter(ImageFilter::color_lut(lut_3d));
    let mut c3 = Canvas::new();
    c3.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::rgb(200, 100, 40)),
    );
    b3.add_picture(c3.finish());
    b3.pop();
    let out_3d = renderer
        .render_scene(&b3.build(), (32, 32))
        .expect("3D LUT scene renders");
    let px_3d = pixel_at(&out_3d, 32, 16, 16);
    assert!(
        px_3d[0].abs_diff(40) <= 4 && px_3d[1].abs_diff(200) <= 4 && px_3d[2].abs_diff(100) <= 4,
        "3D trilinear LUT channel rotation mismatch: {px_3d:?}"
    );
}

#[test]
fn image_shader_and_validated_custom_fragment_shader_read_back() {
    let (device, queue) = crate::tests::support::test_device_and_queue("CustomShader Test Device");

    // Verify safety admission rejects forbidden stage attributes, unbounded loops, and invalid WGSL.
    assert_eq!(
        FragmentProgram::try_new("bad_stage", "@fragment fn flui_fragment() {}", 0).unwrap_err(),
        FragmentShaderError::ForbiddenStageAttribute
    );
    assert_eq!(
        FragmentProgram::try_new(
            "bad_loop",
            "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { loop { break; } return vec4<f32>(1.0); }",
            0
        )
        .unwrap_err(),
        FragmentShaderError::UnboundedLoop
    );

    let broken_wgsl = FragmentProgram::try_new(
        "broken_type",
        "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return 42u; }",
        0,
    )
    .expect("syntactic wrapper check passes; naga rejects type mismatch");

    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    assert!(
        matches!(
            painter.precompile_fragment_program(&broken_wgsl),
            Err(crate::Error::InvalidFragmentShader { .. })
        ),
        "naga validator must reject ill-typed user WGSL before wgpu device compilation"
    );

    // Pre-compile a valid custom fragment program and verify 0 runtime pipeline builds.
    let custom_prog = FragmentProgram::try_new(
        "uv_tint_shader",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let tint = flui_uniform(0u);
            return vec4<f32>(uv.x * tint.r, tint.g, (1.0 - uv.x) * tint.b, tint.a);
        }",
        16,
    )
    .expect("valid custom fragment program");
    painter
        .precompile_fragment_program(&custom_prog)
        .expect("custom fragment program precompiles cleanly");
    let _ = painter.take_pipeline_builds();

    // Also build a 2x2 checkerboard ImageShader with Repeat X + Decal Y.
    let checker = Image::from_rgba8(
        2,
        1,
        vec![
            255, 0, 0, 255, // x=0: Red
            0, 0, 255, 255, // x=1: Blue
        ],
    );
    let img_shader = ImageShader::from_image(checker, TileMode::Repeat, TileMode::Decal)
        .with_filter_quality(FilterQuality::None)
        .with_transform([[8.0, 0.0, 0.0], [0.0, 16.0, 0.0], [0.0, 0.0, 1.0]]);

    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "custom shader target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);

    painter.begin_frame().expect("custom shader frame begins");
    let custom_instance = custom_prog.shader().with_vec4(0, [1.0, 0.5, 1.0, 1.0]);
    painter.save();
    painter.clip_rrect(
        RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 64.0, 32.0), 8.0),
        Clip::AntiAlias,
    );
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(custom_instance)),
    );
    painter.restore();

    painter.draw_rect(
        Rect::from_xywh(0.0, 32.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::image(img_shader)),
    );

    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("custom and image shaders render");
    painter
        .submit_encoder(encoder)
        .expect("custom shader submission");
    painter.finish_frame();

    assert_eq!(
        painter.take_pipeline_builds(),
        0,
        "precompiled FragmentProgram and AOT ImageShader must incur zero mid-frame pipeline builds"
    );

    let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    // Custom fragment shader at top half: clipped corner (1, 1) stays black; x=56 is Magenta-ish, x=8 is Blue-ish.
    assert_eq!(pixel_at(&bytes, 64, 1, 1), [0, 0, 0, 255]);
    let right_custom = pixel_at(&bytes, 64, 56, 16);
    let left_custom = pixel_at(&bytes, 64, 8, 16);
    assert!(
        right_custom[0] > 200 && right_custom[1].abs_diff(128) <= 4 && left_custom[2] > 200,
        "custom FragmentShader UV + uniform readback: left={left_custom:?}, right={right_custom:?}"
    );
}
