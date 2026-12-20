//! GPU readback and pipeline-accounting tests for `FragmentProgram` and
//! `Shader::Image(ImageShader)`.

use std::sync::Arc;

use flui_foundation::geometry::{Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, Clip, FilterQuality, FragmentProgram, FragmentShaderError, Image, ImageShader,
        Paint, Path, Shader, TileMode,
    },
    styling::Color,
};

use crate::painter::FramePainter;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn image_shader_and_fragment_program_precompile_and_read_back() {
    let (device, queue) = crate::tests::support::test_device_and_queue("FragmentProgram Device");

    // 1. Naga AST allow-list rejects extra stage entry points, unbounded `loop {}`,
    //    `discard`, host identifier collisions, and ill-typed WGSL at `try_new` time.
    assert!(matches!(
        FragmentProgram::try_new("bad_stage", "@fragment fn flui_fragment() {}", 0).unwrap_err(),
        FragmentShaderError::ForbiddenStageAttribute | FragmentShaderError::InvalidWgsl { .. }
    ));
    assert_eq!(
        FragmentProgram::try_new(
            "bad_loop",
            "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { loop { break; } return vec4<f32>(1.0); }",
            0,
        )
        .unwrap_err(),
        FragmentShaderError::UnboundedLoop
    );
    assert_eq!(
        FragmentProgram::try_new(
            "bad_discard",
            "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { discard; return vec4<f32>(1.0); }",
            0,
        )
        .unwrap_err(),
        FragmentShaderError::ReservedHostIdentifier {
            ident: "discard".to_owned(),
        }
    );
    assert!(matches!(
        FragmentProgram::try_new(
            "broken_type",
            "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return 42u; }",
            0,
        )
        .unwrap_err(),
        FragmentShaderError::InvalidWgsl { .. }
    ));

    // 2. Without a registration, drawing a new `FragmentProgram`
    //    increments `take_pipeline_builds()`, proving lazy mid-frame compiles are
    //    tracked by the pipeline build counter.
    let unprecompiled_prog = FragmentProgram::try_new(
        "for_loop_shader",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            var acc: f32 = 0.0;
            for (var i: i32 = 0; i < 4; i = i + 1) {
                acc = acc + 0.25;
            }
            return vec4<f32>(0.0, acc, 0.0, 1.0);
        }",
        0,
    )
    .expect("bounded `for` loop is accepted by Naga AST allow-list");

    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let _ = painter.take_pipeline_builds();

    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "fragment program target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);

    painter.begin_frame().expect("unprecompiled frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(unprecompiled_prog.shader())),
    );
    let mut enc0 = crate::frame::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut enc0)
        .expect("unprecompiled shader renders");
    painter
        .submit_encoder(enc0)
        .expect("unprecompiled submission");
    painter.finish_frame();
    assert_eq!(
        painter.take_pipeline_builds(),
        4,
        "the frame builds the program's pipeline and the three image-shader pipelines the \
         program cache is made with"
    );
    let loop_bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&loop_bytes, 64, 8, 8),
        [0, 255, 0, 255],
        "bounded `for` loop fragment program accumulates 4 * 0.25 = 1.0 green"
    );

    // 3. With the program registered, the program's draw builds no pipeline,
    //    and both `Shader::Fragment` (top half) and `Shader::Image` (bottom half) read back.
    let custom_prog = FragmentProgram::try_new(
        "uv_tint_shader",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let tint = flui_uniform(0u);
            return vec4<f32>(uv.x * tint.r, tint.g, (1.0 - uv.x) * tint.b, tint.a);
        }",
        16,
    )
    .expect("valid custom fragment program");
    let registered = crate::pipelines::registered::Programs::default()
        .with(crate::ProgramDraws::new(custom_prog.clone()))
        .expect("an empty list takes a program");
    painter.pipelines_mut().adopt_programs(&registered);
    painter
        .pipelines_mut()
        .build_programs(&device)
        .expect("custom fragment program precompiles cleanly");
    let _ = painter.take_pipeline_builds();

    // 2x1 Red/Blue image tiled `Repeat` along X (8px per texel) and `Decal` along Y
    // (`[0..16)` in local space shifted to `y = 32..48`, leaving `y = 48..64` transparent).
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
        .with_transform([[8.0, 0.0, 0.0], [0.0, 16.0, 32.0], [0.0, 0.0, 1.0]]);

    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);

    painter.begin_frame().expect("precompiled frame begins");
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
        .expect("fragment program and image shader render");
    painter
        .submit_encoder(encoder)
        .expect("shader fill submission");
    painter.finish_frame();

    assert_eq!(
        painter.take_pipeline_builds(),
        1,
        "the precompiled program and the image shader build no pipeline; the one build is the \
         rounded clip's mask pipeline, which no warm-up built for this painter"
    );

    let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(pixel_at(&bytes, 64, 1, 1), [0, 0, 0, 255]);
    let right_custom = pixel_at(&bytes, 64, 56, 16);
    let left_custom = pixel_at(&bytes, 64, 8, 16);
    assert!(
        right_custom[0] > 200 && right_custom[1].abs_diff(128) <= 4 && left_custom[2] > 200,
        "FragmentProgram UV + uniform readback: left={left_custom:?}, right={right_custom:?}"
    );

    // Bottom half ImageShader readback: x=4 is Red, x=12 is Blue, x=20 repeats Red,
    // and y=56 outside Decal Y `[32..48)` stays Black.
    assert_eq!(pixel_at(&bytes, 64, 4, 40), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes, 64, 12, 40), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&bytes, 64, 20, 40), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes, 64, 4, 56), [0, 0, 0, 255]);
}

#[test]
fn fragment_program_renders_exact_path_mesh_under_clip_path_and_advanced_blend() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let prog = FragmentProgram::try_new(
        "solid_green",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("valid fragment program");

    let mut tri = Path::new();
    tri.move_to(Point::new(8.0, 8.0));
    tri.line_to(Point::new(8.0, 56.0));
    tri.line_to(Point::new(56.0, 56.0));
    tri.close();

    let mut clip = Path::new();
    clip.add_rect(Rect::from_ltrb(0.0, 0.0, 40.0, 64.0));

    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(255, 255, 255)),
    );
    cv.save();
    cv.clip_path(&clip);
    let paint = Paint::fill(Color::WHITE)
        .with_shader(Shader::fragment(prog.shader()))
        .with_blend_mode(BlendMode::Difference);
    cv.draw_path(&tri, &paint);
    cv.restore();
    sb.add_picture(cv.finish());

    let pixels = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render fragment-shaded triangle path with ClipPath + Difference blend");

    let inside = pixel_at(&pixels, 64, 16, 48);
    assert!(
        inside[0] > 230 && inside[1] < 25 && inside[2] > 230,
        "inside triangle + ClipPath under Difference blend must be Magenta: {inside:?}"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 24, 14),
        [255, 255, 255, 255],
        "ShaderGeometry::Mesh must not fill outside the tessellated triangle"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 46, 52),
        [255, 255, 255, 255],
        "ClipPath must clip ShaderFillOp"
    );
}
