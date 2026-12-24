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

use crate::{
    device::{domain::DeviceDomain, pipeline_device::PipelineSource},
    painter::FramePainter,
    pipelines::registered::ProgramTable,
};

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

    let domain = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let source = PipelineSource::new(None, domain.pipeline_table());
    let programs = ProgramTable::default();
    let mut painter = FramePainter::with_source(
        domain,
        source,
        programs.clone(),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );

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
    let mut enc0 = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut enc0)
        .expect("unprecompiled shader renders");
    painter
        .submit_encoder(enc0)
        .expect("unprecompiled submission");
    painter.finish_frame();
    assert_eq!(
        painter.take_pipeline_builds(),
        1,
        "the program's pipeline is the one the frame draws with"
    );
    let loop_bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&loop_bytes, 64, 8, 8),
        [0, 255, 0, 255],
        "bounded `for` loop fragment program accumulates 4 * 0.25 = 1.0 green"
    );

    // 3. Registered and found ahead, the program builds no pipeline as it is drawn,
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
    programs
        .register(crate::ProgramDraws::new(custom_prog.clone()))
        .expect("an empty list takes a program");
    for key in programs.pipeline_keys() {
        let set = painter.pipelines_mut().current_mut();
        set.find_registered_program(&device, key);
    }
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
    let custom_instance = custom_prog
        .shader()
        .try_vec4(0, [1.0, 0.5, 1.0, 1.0])
        .expect("finite vec4 at index 0");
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

    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("fragment program and image shader render");
    painter
        .submit_encoder(encoder)
        .expect("shader fill submission");
    painter.finish_frame();

    assert_eq!(
        painter.take_pipeline_builds(),
        2,
        "the program's pipeline was built ahead; the frame builds the rounded clip's mask \
         pipeline and the image shader's"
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

/// Asymmetric 2×2 four-channel image for verifying exact texel addressing,
/// tile modes, and channel order.
/// Red beside green over blue beside yellow.
const ASYMMETRIC_2X2: [u8; 16] = [
    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
];

fn asymmetric_2x2_image() -> Image {
    Image::from_rgba8(2, 2, ASYMMETRIC_2X2.to_vec())
}

/// ADR-0467 Confirmation bullet 1:
/// A program sampling an asymmetric four-channel image at slot 2 with
/// `tile_mode_x: Repeat`, `tile_mode_y: Decal` reads the expected texels; an
/// unbound slot reads transparent.
#[test]
fn fragment_program_samples_asymmetric_image_at_slot_2_repeat_x_decal_y_and_unbound_slot_is_transparent()
 {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::{FilterQuality, ImageSlot};

    // Scale uv by (2.0, 2.0): x repeats twice in [0, 2], y is in-bounds for
    // top half (uv.y < 0.5 -> scaled y < 1.0) and out-of-bounds Decal
    // (transparent) for bottom half (uv.y > 0.5 -> scaled y > 1.0).
    // Slot 0 is unbound and added to verify it reads transparent (0, 0, 0, 0).
    let prog = FragmentProgram::try_new(
        "slot2_repeat_decal",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let s2 = flui_image(2u, uv * vec2<f32>(2.0, 2.0));
            let s0 = flui_image(0u, uv);
            return s2 + s0;
        }",
        0,
    )
    .expect("valid fragment program");

    let img_shader =
        ImageShader::from_image(asymmetric_2x2_image(), TileMode::Repeat, TileMode::Decal)
            .with_filter_quality(FilterQuality::None);
    let frag = prog
        .shader()
        .try_image(ImageSlot::SLOT_2, img_shader)
        .expect("slot 2 is valid");

    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(frag)),
    );
    sb.add_picture(cv.finish());

    let bytes = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render slot 2 repeat/decal");

    // Top-left quadrant of first repeat: (0,0) = Red.
    assert_eq!(pixel_at(&bytes, 64, 8, 8), [255, 0, 0, 255]);
    // Top-right of first repeat: (1,0) = Green.
    assert_eq!(pixel_at(&bytes, 64, 24, 8), [0, 255, 0, 255]);
    // Second horizontal repeat: (0,0) = Red again, (1,0) = Green again.
    assert_eq!(pixel_at(&bytes, 64, 40, 8), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes, 64, 56, 8), [0, 255, 0, 255]);
    // Lower row of first repeat (y in [16..32)): (0,1) = Blue, (1,1) = Yellow.
    assert_eq!(pixel_at(&bytes, 64, 8, 24), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&bytes, 64, 24, 24), [255, 255, 0, 255]);
    // Bottom half (y >= 32): Decal Y reads transparent over black background.
    assert_eq!(pixel_at(&bytes, 64, 8, 48), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes, 64, 40, 48), [0, 0, 0, 255]);
}

/// ADR-0467 Confirmation bullet 2:
/// A program filter with reach `(8, 2)` that reads `flui_input((12, 0))` reads
/// the texel 8 px away, on a full frame and on a partial frame whose damage
/// touches the filter's edge.
#[test]
fn program_filter_clamps_offset_to_declared_reach_on_full_and_partial_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_foundation::geometry::Matrix4;
    use flui_layer::{DamageRect, DamageRegion, FullReason, ImageFilterLayer, Layer, Region};
    use flui_painting::paint::ImageFilter;

    // Reads offset (12, 0), which must clamp to declared reach (8, 2).
    let prog = FragmentProgram::try_new(
        "clamp_reach",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return flui_input(vec2<f32>(12.0, 0.0));
        }",
        0,
    )
    .expect("valid reach clamp program");

    // Vertical stripes inside [16..48, 16..48]:
    // x in [16..24): Red; [24..32): Green; [32..40): Blue; [40..48): Yellow.
    let build_scene = |badge_color: Color| {
        let mut sb = SceneBuilder::new();
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        // Outside-filter animated badge touching the filter's left edge so a
        // partial frame's damage touches [12..20, 16..48].
        bg.draw_rect(
            Rect::from_xywh(12.0, 16.0, 8.0, 32.0),
            &Paint::fill(badge_color),
        );
        sb.add_picture(bg.finish());

        sb.push_image_filter(
            ImageFilter::try_program(prog.shader(), 8.0, 2.0).expect("valid reach"),
        );
        let mut fg = Canvas::new();
        fg.draw_rect(
            Rect::from_xywh(16.0, 16.0, 8.0, 32.0),
            &Paint::fill(Color::RED),
        );
        fg.draw_rect(
            Rect::from_xywh(24.0, 16.0, 8.0, 32.0),
            &Paint::fill(Color::GREEN),
        );
        fg.draw_rect(
            Rect::from_xywh(32.0, 16.0, 8.0, 32.0),
            &Paint::fill(Color::BLUE),
        );
        fg.draw_rect(
            Rect::from_xywh(40.0, 16.0, 8.0, 32.0),
            &Paint::fill(Color::rgb(255, 255, 0)),
        );
        sb.add_picture(fg.finish());
        sb.pop();
        let _ = (
            Matrix4::IDENTITY,
            Layer::from(ImageFilterLayer::new(ImageFilter::blur(0.0))),
        );
        sb.build()
    };

    let full = renderer
        .render_scene(&build_scene(Color::rgb(40, 40, 40)), (64, 64))
        .expect("render full frame");

    // At x=18 (in Red stripe), +8 px lands at x=26 (Green), NOT +12 px at x=30 (Green)
    // and at x=22 (in Red stripe), +8 px lands at x=30 (Green), whereas +12 px would land at x=34 (Blue)!
    assert_eq!(
        pixel_at(&full, 64, 22, 32),
        [0, 255, 0, 255],
        "offset (12, 0) must clamp to +8 px (Green at x=30, not Blue at x=34)"
    );
    // At x=30 (in Green stripe), +8 px lands at x=38 (Blue), whereas +12 px would land at x=42 (Yellow)!
    assert_eq!(
        pixel_at(&full, 64, 30, 32),
        [0, 0, 255, 255],
        "offset (12, 0) must clamp to +8 px (Blue at x=38, not Yellow at x=42)"
    );

    // Now render via retained partial frame whose damage touches the filter's edge.
    let mut retained = renderer
        .retained_capture((64, 64))
        .expect("retained capture");
    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&build_scene(Color::rgb(10, 10, 10)))
        .expect("initial retained frame");
    let partial_damage = DamageRegion::Region(Region::new(
        DamageRect::try_covering(Rect::from_xywh(12.0, 16.0, 14.0, 32.0), (64, 64))
            .expect("valid damage rect")
            .expect("non-empty damage"),
    ));
    retained.apply_damage(partial_damage);
    let _ = retained
        .render_scene(&build_scene(Color::rgb(40, 40, 40)))
        .expect("partial frame");
    let partial = retained.read_rgba().expect("partial readback");

    assert_eq!(
        pixel_at(&partial, 64, 22, 32),
        pixel_at(&full, 64, 22, 32),
        "partial frame touching filter edge must match full frame at x=22"
    );
}

/// ADR-0467 Confirmation bullet 3:
/// A program filter over a layer equals the same program over a captured image
/// of the layer; through ADR-0468 the same over a backdrop.
#[test]
fn program_filter_over_layer_equals_program_over_captured_image_and_over_backdrop() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::{FilterQuality, ImageFilter, ImageSlot};

    // Draw a two-tone layer (left Red, right Blue) and apply a channel-swapping
    // program (swaps R and B).
    let filter_prog = FragmentProgram::try_new(
        "swap_rb_filter",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            let c = flui_input(vec2<f32>(0.0));
            return vec4<f32>(c.b, c.g, c.r, c.a);
        }",
        0,
    )
    .expect("valid filter program");

    let image_prog = FragmentProgram::try_new(
        "swap_rb_image",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let c = flui_image(0u, uv);
            return vec4<f32>(c.b, c.g, c.r, c.a);
        }",
        0,
    )
    .expect("valid image program");

    let draw_content = |cv: &mut Canvas| {
        cv.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 64.0),
            &Paint::fill(Color::RED),
        );
        cv.draw_rect(
            Rect::from_xywh(32.0, 0.0, 32.0, 64.0),
            &Paint::fill(Color::BLUE),
        );
    };

    // 1. Capture the raw layer image.
    let mut raw_sb = SceneBuilder::new();
    let mut raw_cv = Canvas::new();
    draw_content(&mut raw_cv);
    raw_sb.add_picture(raw_cv.finish());
    let raw_bytes = renderer
        .render_scene(&raw_sb.build(), (64, 64))
        .expect("render raw layer");
    let captured = Image::from_rgba8(64, 64, raw_bytes);

    // 2. Render program over the captured image.
    let img_frag = image_prog
        .shader()
        .try_image(
            ImageSlot::SLOT_0,
            ImageShader::from_image(captured, TileMode::Clamp, TileMode::Clamp)
                .with_filter_quality(FilterQuality::None),
        )
        .expect("slot 0");
    let mut img_sb = SceneBuilder::new();
    let mut img_cv = Canvas::new();
    img_cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(img_frag)),
    );
    img_sb.add_picture(img_cv.finish());
    let via_image = renderer
        .render_scene(&img_sb.build(), (64, 64))
        .expect("render via image");

    // 3. Render program as a layer ImageFilter::Program.
    let mut layer_sb = SceneBuilder::new();
    layer_sb.push_image_filter(
        ImageFilter::try_program(filter_prog.shader(), 0.0, 0.0).expect("reach 0"),
    );
    let mut layer_cv = Canvas::new();
    draw_content(&mut layer_cv);
    layer_sb.add_picture(layer_cv.finish());
    layer_sb.pop();
    let via_layer = renderer
        .render_scene(&layer_sb.build(), (64, 64))
        .expect("render via layer filter");

    // 4. Render program as a BackdropFilterLayer (ADR-0468).
    use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer, Scene};
    let mut bg_cv = Canvas::new();
    draw_content(&mut bg_cv);
    let mut backdrop_tree = LayerTree::new(Layer::from(PictureLayer::new(bg_cv.finish())));
    backdrop_tree.push_child(
        backdrop_tree.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::try_program(filter_prog.shader(), 0.0, 0.0).expect("reach 0"),
            BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        )),
    );
    let via_backdrop = renderer
        .render_scene(&Scene::new(backdrop_tree), (64, 64))
        .expect("render via backdrop filter");

    assert_eq!(
        via_layer, via_image,
        "layer program filter must equal image program"
    );
    assert_eq!(
        via_backdrop, via_image,
        "backdrop program filter must equal image program"
    );
    // Sanity check: Red swapped to Blue on the left, Blue swapped to Red on the right.
    assert_eq!(pixel_at(&via_layer, 64, 16, 32), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&via_layer, 64, 48, 32), [255, 0, 0, 255]);
}

/// ADR-0467 Confirmation bullet 6 & T9 trap #3:
/// A program filter whose slot image is missing draws nothing (not the
/// unfiltered content) and counts one `shader_images_missing`; a program mask
/// whose slot image is missing likewise draws nothing (not the unmasked
/// content).
#[test]
fn a_program_filter_whose_pipeline_fails_draws_nothing_not_the_unfiltered_content() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_layer::{DamageRegion, FullReason};
    use flui_painting::paint::{ImageFilter, ImageSlot};

    let prog = FragmentProgram::try_new(
        "missing_slot_filter",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return flui_input(vec2<f32>(0.0)) + flui_image(0u, uv);
        }",
        0,
    )
    .expect("valid program");

    // Bound slot 0 with `image: None` (missing image).
    let broken_shader = prog
        .shader()
        .try_image(
            ImageSlot::SLOT_0,
            ImageShader::new(TileMode::Clamp, TileMode::Clamp),
        )
        .expect("slot 0");

    // 1. Program filter over bright red content on a black background.
    let mut filter_sb = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    filter_sb.add_picture(bg.finish());
    filter_sb.push_image_filter(
        ImageFilter::try_program(broken_shader.clone(), 0.0, 0.0).expect("reach 0"),
    );
    let mut fg = Canvas::new();
    fg.draw_rect(
        Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        &Paint::fill(Color::RED),
    );
    filter_sb.add_picture(fg.finish());
    filter_sb.pop();

    let mut retained = renderer
        .retained_capture((64, 64))
        .expect("retained capture");
    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&filter_sb.build())
        .expect("render frame with missing slot image");
    let pixels = retained.read_rgba().expect("filter readback");
    let counters = retained.counters();
    assert_eq!(
        pixel_at(&pixels, 64, 32, 32),
        [0, 0, 0, 255],
        "refused program filter must draw nothing, not the unfiltered red content"
    );
    assert_eq!(
        counters.shader_images_missing, 1,
        "refused program filter must count exactly one shader_images_missing"
    );

    // 2. Program mask over bright green content on a black background.
    use flui_layer::{Layer, LayerTree, PictureLayer, Scene, ShaderMaskLayer};
    let mut mbg = Canvas::new();
    mbg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    let mut mask_tree = LayerTree::new(Layer::from(PictureLayer::new(mbg.finish())));
    let mask_node = mask_tree.push_child(
        mask_tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::fragment(broken_shader),
            BlendMode::DstIn,
            Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        )),
    );
    let mut mfg = Canvas::new();
    mfg.draw_rect(
        Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        &Paint::fill(Color::GREEN),
    );
    mask_tree.push_child(mask_node, Layer::from(PictureLayer::new(mfg.finish())));

    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&Scene::new(mask_tree))
        .expect("render frame with missing mask slot image");
    let mask_pixels = retained.read_rgba().expect("mask readback");
    let mask_counters = retained.counters();
    assert_eq!(
        pixel_at(&mask_pixels, 64, 32, 32),
        [0, 0, 0, 255],
        "refused program mask must draw nothing, not the unmasked green content"
    );
    assert_eq!(
        mask_counters.shader_images_missing, 1,
        "refused program mask must count exactly one shader_images_missing"
    );
}

/// ADR-0467 Confirmation bullet 7 & T9 trap #8:
/// A program registered for `Filter` draws its first filter frame with 0
/// mid-frame pipeline builds; a program registered for another target format
/// (or another use) builds on the frame and reports `pipeline_builds > 0`.
#[test]
fn a_program_registered_for_another_target_format_builds_on_the_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::ImageFilter;

    let prog_registered = FragmentProgram::try_new(
        "prewarmed_filter",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return flui_input(vec2<f32>(0.0));
        }",
        0,
    )
    .expect("valid filter program");

    let prog_paint_only = FragmentProgram::try_new(
        "paint_only_prog",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return flui_input(vec2<f32>(0.0)) * vec4<f32>(0.5, 1.0, 1.0, 1.0);
        }",
        0,
    )
    .expect("valid paint-only program");

    renderer
        .register_fragment_program(
            crate::ProgramDraws::new(prog_registered.clone())
                .paint(false)
                .filter(true),
        )
        .expect("register filter program");
    renderer
        .register_fragment_program(crate::ProgramDraws::new(prog_paint_only.clone()))
        .expect("register paint-only program");

    let build_filter_scene = |prog: &FragmentProgram| {
        let mut sb = SceneBuilder::new();
        sb.push_image_filter(ImageFilter::try_program(prog.shader(), 0.0, 0.0).expect("reach 0"));
        let mut cv = Canvas::new();
        cv.draw_rect(
            Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
            &Paint::fill(Color::RED),
        );
        sb.add_picture(cv.finish());
        sb.pop();
        sb.build()
    };

    // Warm up standard filter pipelines once on Rgba8Unorm.
    let mut warmup_sb = SceneBuilder::new();
    warmup_sb.push_image_filter(ImageFilter::blur(0.0));
    let mut warmup_cv = Canvas::new();
    warmup_cv.draw_rect(
        Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
        &Paint::fill(Color::BLACK),
    );
    warmup_sb.add_picture(warmup_cv.finish());
    warmup_sb.pop();
    let _ = renderer
        .render_scene(&warmup_sb.build(), (64, 64))
        .expect("warmup frame");

    // First filter frame of the program registered for Filter: 0 pipeline builds!
    let _ = renderer
        .render_scene(&build_filter_scene(&prog_registered), (64, 64))
        .expect("first filter frame of registered program");
    assert_eq!(
        renderer.last_counters().pipeline_builds,
        0,
        "program registered for Filter must draw its first filter frame with 0 pipeline builds"
    );

    // First filter frame of the program registered only for Paint: builds on frame!
    let _ = renderer
        .render_scene(&build_filter_scene(&prog_paint_only), (64, 64))
        .expect("first filter frame of paint-only program");
    assert!(
        renderer.last_counters().pipeline_builds >= 1,
        "program registered only for Paint must report >= 1 pipeline build on its first filter frame"
    );

    // Drawing `prog_registered` on a different target format (`Rgba16Float`)
    // that was not warmed for it builds on the frame and reports `pipeline_builds >= 1`.
    let _ = renderer
        .render_scene_rgba16f(&build_filter_scene(&prog_registered), (64, 64))
        .expect("render filter program on Rgba16Float");
    assert!(
        renderer.last_counters().pipeline_builds >= 1,
        "program warmed only for Rgba8Unorm must build on the frame for Rgba16Float"
    );
}

/// T9 trap #4:
/// Under an anisotropic scale `(3, 2)` with declared reach `(8, 2)`, the
/// mapped device reach is `(24, 4)` per axis: `flui_input((30, 0))` clamps to
/// `+24` device px (not `+8` and not `+30`), and `flui_input((0, 10))` clamps
/// to `+4` device px (not `+24` and not `+10`).
#[test]
fn program_filter_damage_and_clamp_use_one_mapped_reach_per_axis() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_foundation::geometry::Matrix4;
    use flui_painting::paint::ImageFilter;

    // Sample (+30, 0) in top half and (0, +10) in bottom half.
    let prog = FragmentProgram::try_new(
        "aniso_reach_probe",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            if (uv.y < 0.5) {
                return flui_input(vec2<f32>(30.0, 0.0));
            }
            return flui_input(vec2<f32>(0.0, 10.0));
        }",
        0,
    )
    .expect("valid anisotropic reach program");

    let mut sb = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 128.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    sb.add_picture(bg.finish());

    sb.push_transform(flui_layer::TransformLayer::at_rest(Matrix4::scaling(
        3.0, 2.0, 1.0,
    )));
    sb.push_image_filter(ImageFilter::try_program(prog.shader(), 8.0, 2.0).expect("valid reach"));
    // In node space (scaled by 3x, 2x):
    // Top half (node y in [0..16) -> device y in [0..32)):
    //   node x in [0..10) -> device x [0..30): Red
    //   node x in [10..12) -> device x [30..36): Green (at x=8 + 24 = 32!)
    //   node x in [12..20) -> device x [36..60): Blue  (at x=8 + 30 = 38!)
    // Bottom half (node y in [16..32) -> device y in [32..64)):
    //   node y in [16..20) -> device y [32..40): Red
    //   node y in [20..22) -> device y [40..44): Green (at y=38 + 4 = 42!)
    //   node y in [22..32) -> device y [44..64): Blue  (at y=38 + 10 = 48!)
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 10.0, 16.0),
        &Paint::fill(Color::RED),
    );
    cv.draw_rect(
        Rect::from_xywh(10.0, 0.0, 2.0, 16.0),
        &Paint::fill(Color::GREEN),
    );
    cv.draw_rect(
        Rect::from_xywh(12.0, 0.0, 8.0, 16.0),
        &Paint::fill(Color::BLUE),
    );
    cv.draw_rect(
        Rect::from_xywh(0.0, 16.0, 20.0, 4.0),
        &Paint::fill(Color::RED),
    );
    cv.draw_rect(
        Rect::from_xywh(0.0, 20.0, 20.0, 2.0),
        &Paint::fill(Color::GREEN),
    );
    cv.draw_rect(
        Rect::from_xywh(0.0, 22.0, 20.0, 10.0),
        &Paint::fill(Color::BLUE),
    );
    sb.add_picture(cv.finish());
    sb.pop();
    sb.pop();

    let bytes = renderer
        .render_scene(&sb.build(), (128, 64))
        .expect("render anisotropic program filter");

    // Device (8, 8): +24 px -> device x=32 (Green). If unclamped (+30 -> x=38) it would be Blue; if unscaled (+8 -> x=16) Red!
    assert_eq!(
        pixel_at(&bytes, 128, 8, 8),
        [0, 255, 0, 255],
        "horizontal reach 8 under scale_x=3 must clamp offset 30 to +24 device px (Green)"
    );
    // Device (8, 38): +4 px -> device y=42 (Green). If unclamped (+10 -> y=48) Blue; if using X reach (+24 -> y=62) Blue!
    assert_eq!(
        pixel_at(&bytes, 128, 8, 38),
        [0, 255, 0, 255],
        "vertical reach 2 under scale_y=2 must clamp offset 10 to +4 device px (Green)"
    );
}

/// T9 trap #5:
/// Input past the content's bounds reads transparent even when the backing
/// pooled target is larger than the content and dirty from an earlier frame.
#[test]
fn program_filter_input_past_content_reads_transparent_over_a_dirty_pooled_target() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::ImageFilter;

    // Step 1: dirty the pooled targets with bright magenta everywhere using a
    // full-frame blur.
    let mut dirty_sb = SceneBuilder::new();
    dirty_sb.push_image_filter(ImageFilter::blur(1.0));
    let mut dirty_cv = Canvas::new();
    dirty_cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(255, 0, 255)),
    );
    dirty_sb.add_picture(dirty_cv.finish());
    dirty_sb.pop();
    let _ = renderer
        .render_scene(&dirty_sb.build(), (64, 64))
        .expect("dirty pool pass");

    // Step 2: small content [16..32, 16..32] filtered by a program that reads
    // `flui_input((6.5, 0.0))` (straddling/past the right edge of content).
    let prog = FragmentProgram::try_new(
        "read_past_edge",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return flui_input(vec2<f32>(6.5, 0.0));
        }",
        0,
    )
    .expect("valid edge-reading program");

    let mut sb = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    sb.add_picture(bg.finish());
    sb.push_image_filter(ImageFilter::try_program(prog.shader(), 8.0, 0.0).expect("valid reach"));
    let mut fg = Canvas::new();
    fg.draw_rect(
        Rect::from_xywh(16.0, 16.0, 16.0, 16.0),
        &Paint::fill(Color::GREEN),
    );
    sb.add_picture(fg.finish());
    sb.pop();

    let bytes = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render small program filter");

    // At x=30, +6.5 px reads x=36.5, which is outside [16..32]: must be
    // transparent (leaving Black background), never Magenta from the dirty pool!
    assert_eq!(
        pixel_at(&bytes, 64, 30, 24),
        [0, 0, 0, 255],
        "sample past content over a dirty pooled target must read transparent"
    );
    // At x=20, +6.5 px reads x=26.5 (inside [16..32]): Green.
    assert_eq!(pixel_at(&bytes, 64, 20, 24), [0, 255, 0, 255]);
}

/// T9 trap #6:
/// `uv` is normalised over the node's unclipped content bounds and `frag_coord`
/// is in node space, so full and partial frames produce identical pixels for a
/// program reading `uv` and `frag_coord`.
#[test]
fn program_filter_uv_and_frag_coord_match_between_full_and_partial_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_layer::{DamageRect, DamageRegion, FullReason, Region};
    use flui_painting::paint::ImageFilter;

    let prog = FragmentProgram::try_new(
        "uv_and_frag_coord",
        "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let b = clamp(fc.x / 64.0, 0.0, 1.0);
            return vec4<f32>(uv.x, uv.y, b, 1.0);
        }",
        0,
    )
    .expect("valid uv+frag_coord program");

    let build_scene = || {
        let mut sb = SceneBuilder::new();
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        sb.add_picture(bg.finish());
        sb.push_image_filter(ImageFilter::try_program(prog.shader(), 0.0, 0.0).expect("reach 0"));
        let mut fg = Canvas::new();
        fg.draw_rect(
            Rect::from_xywh(10.0, 10.0, 44.0, 44.0),
            &Paint::fill(Color::WHITE),
        );
        sb.add_picture(fg.finish());
        sb.pop();
        sb.build()
    };

    let scene = build_scene();
    let full = renderer
        .render_scene(&scene, (64, 64))
        .expect("render full uv+frag_coord frame");

    let mut retained = renderer
        .retained_capture((64, 64))
        .expect("retained capture");
    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&scene)
        .expect("initial retained frame");
    // Partial damage covering only a sub-slice of the node [24..40, 24..40].
    let damage = DamageRegion::Region(Region::new(
        DamageRect::try_covering(Rect::from_xywh(24.0, 24.0, 16.0, 16.0), (64, 64))
            .expect("valid damage rect")
            .expect("non-empty damage"),
    ));
    retained.apply_damage(damage);
    let _ = retained.render_scene(&scene).expect("partial frame");
    let partial = retained.read_rgba().expect("partial readback");

    assert_eq!(
        partial, full,
        "partial frame for program reading uv and frag_coord must match full frame pixel-for-pixel"
    );
}

/// T9 trap #7:
/// A `ShaderMask` with `Shader::Fragment` draws over the mask's bounds (not
/// the whole working viewport), so `uv` is normalised over the mask bounds.
#[test]
fn a_program_mask_uv_is_normalised_over_the_mask_bounds() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // Mask is opaque for uv.x >= 0.5 and transparent for uv.x < 0.5.
    let mask_prog = FragmentProgram::try_new(
        "half_mask",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let a = select(0.0, 1.0, uv.x >= 0.5);
            return vec4<f32>(1.0, 1.0, 1.0, a);
        }",
        0,
    )
    .expect("valid mask program");

    use flui_layer::{Layer, LayerTree, PictureLayer, Scene, ShaderMaskLayer};
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(bg.finish())));

    // Mask bounds sit at x=[32..64] (right half of the 64x64 viewport).
    // Its midpoint is x=48 (uv.x == 0.5 over mask bounds), NOT x=32 (viewport midpoint)!
    let mask_node = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::fragment(mask_prog.shader()),
            BlendMode::DstIn,
            Rect::from_xywh(32.0, 0.0, 32.0, 64.0),
        )),
    );
    let mut fg = Canvas::new();
    fg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::RED),
    );
    tree.push_child(mask_node, Layer::from(PictureLayer::new(fg.finish())));

    let bytes = renderer
        .render_scene(&Scene::new(tree), (64, 64))
        .expect("render fragment program shader mask");

    // Left half of mask bounds [32..48): uv.x < 0.5 -> masked out (Black).
    assert_eq!(
        pixel_at(&bytes, 64, 40, 32),
        [0, 0, 0, 255],
        "x=40 is in the left half of mask bounds [32..64] (uv.x=0.25) and must be masked out"
    );
    // Right half of mask bounds [48..64): uv.x >= 0.5 -> visible (Red).
    assert_eq!(
        pixel_at(&bytes, 64, 56, 32),
        [255, 0, 0, 255],
        "x=56 is in the right half of mask bounds [32..64] (uv.x=0.75) and must remain visible"
    );
}

/// `flui_image` weighs the texels of its slot in the shader, where an image shader
/// lets the sampler. An image without a range, read at level zero, is the same picture under every
/// `FilterQuality` and `TileMode`. No pixel's centre lies on the side between two texels:
/// adapters differ there in the texel that a mirrored axis reads.
#[test]
fn flui_image_matches_an_image_shader_under_every_filter_quality_and_tile_mode() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::{FilterQuality, ImageSlot};

    let prog = FragmentProgram::try_new(
        "match_image_shader",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return flui_image(0u, uv * vec2<f32>(2.0, 2.0) - vec2<f32>(0.5, 0.5));
        }",
        0,
    )
    .expect("valid image matcher program");

    // Same transform on ImageShader over a 32×32 rect:
    // uv = (x / 32, y / 32), raw_uv = uv * 2 - 0.5 = (x/16 - 0.5, y/16 - 0.5)
    // img_px = raw_uv * 2 = (x/8 - 1, y/8 - 1) => forward transform: scale(8, 8) + translate(8, 8)
    let transform = [[8.0, 0.0, 8.0], [0.0, 8.0, 8.0], [0.0, 0.0, 1.0]];

    // One from a rectangle of the atlas, and one from a texture of its own.
    let half_floats = crate::tests::support::half_float_image(2, 2, &ASYMMETRIC_2X2);
    for (kept, img) in [
        ("atlas", asymmetric_2x2_image()),
        ("own texture", half_floats),
    ] {
        for quality in [
            FilterQuality::None,
            FilterQuality::Low,
            FilterQuality::Medium,
            FilterQuality::High,
        ] {
            for mode in [
                TileMode::Clamp,
                TileMode::Repeat,
                TileMode::Mirror,
                TileMode::Decal,
            ] {
                let img_shader = ImageShader::from_image(img.clone(), mode, mode)
                    .with_filter_quality(quality)
                    .with_transform(transform);
                let frag_shader = prog
                    .shader()
                    .try_image(
                        ImageSlot::SLOT_0,
                        ImageShader::from_image(img.clone(), mode, mode)
                            .with_filter_quality(quality),
                    )
                    .expect("slot 0");

                let mut sb_img = SceneBuilder::new();
                let mut cv_img = Canvas::new();
                cv_img.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    &Paint::fill(Color::BLACK),
                );
                cv_img.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::Image(img_shader)),
                );
                sb_img.add_picture(cv_img.finish());
                let expected = renderer
                    .render_scene(&sb_img.build(), (32, 32))
                    .expect("render Shader::Image");

                let mut sb_frag = SceneBuilder::new();
                let mut cv_frag = Canvas::new();
                cv_frag.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    &Paint::fill(Color::BLACK),
                );
                cv_frag.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    &Paint::fill(Color::WHITE).with_shader(Shader::fragment(frag_shader)),
                );
                sb_frag.add_picture(cv_frag.finish());
                let actual = renderer
                    .render_scene(&sb_frag.build(), (32, 32))
                    .expect("render FragmentShader flui_image");

                let max_diff = expected
                    .iter()
                    .zip(actual.iter())
                    .map(|(&a, &b)| a.abs_diff(b))
                    .max()
                    .unwrap_or(0);
                // The sampler keeps eight bits of the weights of the cubic's fetches.
                let within = if quality == FilterQuality::High { 2 } else { 1 };
                assert!(
                    max_diff <= within,
                    "flui_image must match Shader::Image from its {kept} for quality={quality:?} mode={mode:?}, max channel diff={max_diff}"
                );
            }
        }
    }
}

/// Slot `ImageShader::with_transform(...)` is inverted and applied to `uv`
/// inside `flui_image(slot, uv)` before tiling/sampling (ADR-0467 §1).
#[test]
fn flui_image_applies_slot_image_shader_transform() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_painting::paint::{FilterQuality, ImageSlot};

    let prog = FragmentProgram::try_new(
        "slot_transform",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return flui_image(0u, uv);
        }",
        0,
    )
    .expect("valid slot transform program");

    // Forward transform: scale(0.5, 1.0) + translate(0.25, 0.0).
    // Inverse maps uv.x in [0.25..0.75] -> [0.0..1.0], and outside [0.25..0.75]
    // is out of [0, 1] -> Decal transparent!
    let slot_transform = [[0.5, 0.0, 0.25], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let frag = prog
        .shader()
        .try_image(
            ImageSlot::SLOT_0,
            ImageShader::from_image(asymmetric_2x2_image(), TileMode::Decal, TileMode::Decal)
                .with_filter_quality(FilterQuality::None)
                .with_transform(slot_transform),
        )
        .expect("slot 0");

    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(frag)),
    );
    sb.add_picture(cv.finish());

    let bytes = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render transformed slot image");

    // x=8 (uv.x=0.125 < 0.25): outside Decal -> Black background.
    assert_eq!(pixel_at(&bytes, 64, 8, 16), [0, 0, 0, 255]);
    // x=24 (uv.x=0.375 -> transformed_uv.x=0.25, top row): Red (0,0).
    assert_eq!(pixel_at(&bytes, 64, 24, 16), [255, 0, 0, 255]);
    // x=40 (uv.x=0.625 -> transformed_uv.x=0.75, top row): Green (1,0).
    assert_eq!(pixel_at(&bytes, 64, 40, 16), [0, 255, 0, 255]);
    // x=56 (uv.x=0.875 > 0.75): outside Decal -> Black background.
    assert_eq!(pixel_at(&bytes, 64, 56, 16), [0, 0, 0, 255]);
}

/// `ImageFilter::Program` wrapping a subtree with nested layers (`OpacityLayer`)
/// keeps `FilterOp::content_bounds` independent of partial-frame damage so `uv`
/// matches pixel-for-pixel between full and partial frames (ADR-0467 §2).
#[test]
fn program_filter_over_nested_opacity_layer_matches_between_full_and_partial_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_layer::{DamageRect, DamageRegion, FullReason, Region};
    use flui_painting::paint::ImageFilter;

    let prog = FragmentProgram::try_new(
        "nested_layer_uv",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, uv.y, 0.5, 1.0);
        }",
        0,
    )
    .expect("valid nested layer uv program");

    let build_scene = || {
        let mut sb = SceneBuilder::new();
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        sb.add_picture(bg.finish());
        sb.push_image_filter(ImageFilter::try_program(prog.shader(), 0.0, 0.0).expect("reach 0"));
        // Nested OpacityLayer forces `FilterOp::items` to be non-empty.
        sb.push_opacity(0.8);
        let mut fg = Canvas::new();
        fg.draw_rect(
            Rect::from_xywh(10.0, 10.0, 44.0, 44.0),
            &Paint::fill(Color::WHITE),
        );
        sb.add_picture(fg.finish());
        sb.pop();
        sb.pop();
        sb.build()
    };

    let scene = build_scene();
    let full = renderer
        .render_scene(&scene, (64, 64))
        .expect("render full nested layer frame");

    let mut retained = renderer
        .retained_capture((64, 64))
        .expect("retained capture");
    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&scene)
        .expect("initial retained frame");
    let damage = DamageRegion::Region(Region::new(
        DamageRect::try_covering(Rect::from_xywh(24.0, 24.0, 16.0, 16.0), (64, 64))
            .expect("valid damage rect")
            .expect("non-empty damage"),
    ));
    retained.apply_damage(damage);
    let _ = retained.render_scene(&scene).expect("partial frame");
    let partial = retained.read_rgba().expect("partial readback");

    assert_eq!(
        partial, full,
        "partial frame for ImageFilter::Program over nested OpacityLayer must match full frame"
    );
}

/// `Shader::Image(ImageShader { image: None, .. })` refuses the draw and
/// counts one `RasterCounters::shader_images_missing` (ADR-0467 §1).
#[test]
fn image_shader_without_image_counts_shader_images_missing() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    use flui_layer::{DamageRegion, FullReason};

    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    cv.draw_rect(
        Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        &Paint::fill(Color::RED).with_shader(Shader::Image(ImageShader::new(
            TileMode::Clamp,
            TileMode::Clamp,
        ))),
    );
    sb.add_picture(cv.finish());

    let mut retained = renderer
        .retained_capture((64, 64))
        .expect("retained capture");
    retained.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    let _ = retained
        .render_scene(&sb.build())
        .expect("render frame with missing ImageShader image");
    let pixels = retained.read_rgba().expect("readback");
    assert_eq!(
        pixel_at(&pixels, 64, 32, 32),
        [0, 0, 0, 255],
        "ImageShader with image: None must draw nothing"
    );
    assert_eq!(
        retained.counters().shader_images_missing,
        1,
        "ImageShader with image: None must count one shader_images_missing"
    );
}

/// A frame admits what each fill with a shader binds before it binds it: Direct3D 12 has room for
/// a fixed number of bound resources, and a device that runs out of it is lost.
///
/// Red-check: leave `reserve_prepared` out of `GpuReplay::replay_shader_fill` and the frames of 40
/// fills are drawn.
#[test]
fn a_frame_admits_what_its_shader_fills_bind() {
    use crate::device::domain::{PreparedCost, PreparedIrLimits};

    let program = FragmentProgram::try_new(
        "admitted",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0); }",
        0,
    )
    .expect("a valid program");
    let image = ImageShader::from_image(asymmetric_2x2_image(), TileMode::Repeat, TileMode::Repeat);
    for shader in [Shader::fragment(program.shader()), Shader::Image(image)] {
        for (fills, admitted) in [(8, true), (40, false)] {
            let (device, queue) = crate::tests::support::noop_device_and_queue();
            let domain = DeviceDomain::with_limits(
                Arc::clone(&device),
                queue,
                PreparedIrLimits {
                    cost: PreparedCost::objects(64),
                    ..PreparedIrLimits::default()
                },
            );
            let source = PipelineSource::new(None, domain.pipeline_table());
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let mut painter = FramePainter::with_source(
                domain,
                source,
                ProgramTable::default(),
                format,
                (64, 64),
            );
            let (target, _view) =
                crate::tests::support::create_sampleable_target(&device, "fills", 64, 64, format);
            painter.begin_frame().expect("the frame begins");
            for row in 0..fills {
                painter.draw_rect(
                    Rect::from_xywh(0.0, f64::from(row), 64.0, 1.0),
                    &Paint::fill(Color::WHITE).with_shader(shader.clone()),
                );
            }
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            let drawn = painter.render_to_texture(&target, &mut encoder);
            assert_eq!(drawn.is_ok(), admitted, "{fills} fills: {drawn:?}");
        }
    }
}
