//! Single-coverage non-idempotent stroke readback, resource, and hard-limit
//! confirmation tests (ADR-0481 §1-§4).

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{DamageRect, DamageRegion, FullReason, Region, Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, Clip, ClipOp, DashPattern, FragmentProgram, Image, ImageShader, Paint, Path,
        PointMode, Shader, StrokeCap, StrokeJoin, TileMode,
    },
    styling::Color,
};

use crate::{
    blit::SurfaceBlitter,
    device::{
        RenderTarget,
        clear::ClearColor,
        encoder::FrameEncoder,
        phases::PhaseClock,
        samples::{DepthUse, Samples, SingleCoverage},
    },
    frame::{
        damage::FramePlan,
        protocol::{FrameMeasure, FrameOutput, FrameProtocol, FrameTarget},
    },
    painter::FramePainter,
    record::command_ir::{DrawSegment, TessEdges, TessellatedBatch},
    replay::sample_pass::{PassGpu, RenderTargetPass as _, TessellatedEdges},
    resources::GpuResources,
    shaders::keys::PipelineKey,
    surface::{color::OutputEncoding, present::SwapchainFrame},
};

const SIDE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn scene_from(draw: impl FnOnce(&mut Canvas)) -> Scene {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

fn render_pixels(renderer: &crate::headless::HeadlessRenderer, scene: &Scene) -> Vec<u8> {
    renderer
        .render_scene(scene, (SIDE, SIDE))
        .expect("scene renders to pixels")
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * SIDE + x) * 4) as usize;
    [
        pixels[idx],
        pixels[idx + 1],
        pixels[idx + 2],
        pixels[idx + 3],
    ]
}

fn assert_channel_near(actual: u8, expected: u8, tolerance: u8, label: &str) {
    let diff = actual.abs_diff(expected);
    assert!(
        diff <= tolerance,
        "{label}: expected {expected} +/- {tolerance}, got {actual}"
    );
}

/// Builds a self-crossing path whose two arms cross at `90` degrees at
/// `(64, 64)`.
fn right_angle_crossing_path() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(20.0, 64.0));
    path.line_to(Point::new(108.0, 64.0));
    path.line_to(Point::new(108.0, 108.0));
    path.line_to(Point::new(64.0, 108.0));
    path.line_to(Point::new(64.0, 20.0));
    path
}

/// Builds a self-crossing path whose two arms cross at roughly `17` degrees at
/// `(64, 64)`.
fn acute_crossing_path() -> Path {
    let angle = 17.0_f64.to_radians();
    let dx = 44.0 * angle.cos();
    let dy = 44.0 * angle.sin();
    let mut path = Path::new();
    path.move_to(Point::new(20.0, 64.0));
    path.line_to(Point::new(108.0, 64.0));
    path.line_to(Point::new(64.0 + dx, 64.0 + dy));
    path.line_to(Point::new(64.0 - dx, 64.0 - dy));
    path
}

/// A stroked `Path` loop crossing itself at `90°` and at `17°` with `SrcOver`
/// `alpha = 0.5` (`stroke_width = 20.0`) over an opaque black backdrop reads
/// `128/255` within `2/255` in both the non-overlapping arms and the crossing
/// interior, and so do a stroked gradient, a stroked `ImageShader` with
/// `alpha = 0.5` texels, and a stroked `FragmentProgram` returning
/// `alpha = 0.5` (ADR-0481 Confirmation).
#[test]
fn self_looping_path() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg = Paint::fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));

    // 1. Solid 90-degree crossing.
    let p90 = right_angle_crossing_path();
    let solid_paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0).with_shared_edges(true);
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&p90, &solid_paint);
        }),
    );
    let arm = pixel(&pixels, 32, 64);
    let cross = pixel(&pixels, 64, 64);
    assert_channel_near(arm[0], 128, 2, "90-deg solid arm red");
    assert_channel_near(cross[0], 128, 2, "90-deg solid crossing red");

    // 2. Solid 17-degree crossing.
    let p17 = acute_crossing_path();
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&p17, &solid_paint);
        }),
    );
    let arm17 = pixel(&pixels, 24, 64);
    let cross17 = pixel(&pixels, 64, 64);
    assert_channel_near(arm17[0], 128, 2, "17-deg solid arm red");
    assert_channel_near(cross17[0], 128, 2, "17-deg solid crossing red");

    // 3. Linear gradient stroke at alpha = 0.5.
    let grad_paint = Paint::stroke(Color::WHITE, 20.0)
        .with_shared_edges(true)
        .with_shader(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(f64::from(SIDE), 0.0),
            [Color::rgba(255, 0, 0, 128), Color::rgba(255, 0, 0, 128)],
            TileMode::Clamp,
        ));
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&p90, &grad_paint);
        }),
    );
    assert_channel_near(pixel(&pixels, 32, 64)[0], 128, 2, "gradient arm red");
    assert_channel_near(pixel(&pixels, 64, 64)[0], 128, 2, "gradient crossing red");

    // 4. Stroked ImageShader with alpha = 0.5 texels.
    let mut texels = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        texels.extend_from_slice(&[255, 0, 0, 128]);
    }
    let img = Image::from_rgba8(4, 4, texels);
    let img_paint = Paint::stroke(Color::WHITE, 20.0)
        .with_shared_edges(true)
        .with_shader(Shader::image(ImageShader::from_image(
            img,
            TileMode::Repeat,
            TileMode::Repeat,
        )));
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&p90, &img_paint);
        }),
    );
    assert_channel_near(pixel(&pixels, 32, 64)[0], 128, 2, "image shader arm red");
    assert_channel_near(
        pixel(&pixels, 64, 64)[0],
        128,
        2,
        "image shader crossing red",
    );

    // 5. Stroked FragmentProgram returning alpha = 0.5.
    let program = FragmentProgram::try_new(
        "half_alpha_stroke",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(1.0, 0.0, 0.0, 0.5);
        }",
        0,
    )
    .expect("valid fragment program");
    let frag_paint = Paint::stroke(Color::WHITE, 20.0)
        .with_shared_edges(true)
        .with_shader(Shader::fragment(program.shader()));
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&p90, &frag_paint);
        }),
    );
    assert_channel_near(
        pixel(&pixels, 32, 64)[0],
        128,
        2,
        "fragment program arm red",
    );
    assert_channel_near(
        pixel(&pixels, 64, 64)[0],
        128,
        2,
        "fragment program crossing red",
    );
}

/// `Canvas::draw_points_with_mode(PointMode::Lines, ...)` with two crossing
/// segments and three pairwise-crossing segments at `alpha = 0.5` reads
/// `128/255` within `2/255` at each crossing and keeps `StrokeCap::Round` and
/// `StrokeCap::Square` caps at each segment end (ADR-0481 Confirmation).
#[test]
fn crossing_point_mode_lines() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg = Paint::fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));

    // Two crossing segments with Round caps.
    let paint_round = Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0)
        .with_shared_edges(true)
        .with_stroke_cap(StrokeCap::Round);
    let two_lines = [
        Point::new(24.0, 64.0),
        Point::new(104.0, 64.0),
        Point::new(64.0, 24.0),
        Point::new(64.0, 104.0),
    ];
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_points_with_mode(PointMode::Lines, two_lines.to_vec(), &paint_round);
        }),
    );
    assert_channel_near(pixel(&pixels, 64, 64)[0], 128, 2, "two lines crossing");
    // Round cap extends 10 px past x = 104 along y = 64: pixel (111, 64) is inside cap.
    assert_channel_near(pixel(&pixels, 111, 64)[0], 128, 2, "round cap interior");
    // Corner of square cap at (112, 72) is outside the round cap (distance > 10).
    assert_eq!(pixel(&pixels, 112, 72)[0], 0, "outside round cap corner");

    // Three pairwise-crossing segments with Square caps.
    let paint_square = Paint::stroke(Color::rgba(0, 255, 0, 128), 16.0)
        .with_shared_edges(true)
        .with_stroke_cap(StrokeCap::Square);
    let three_lines = [
        Point::new(24.0, 64.0),
        Point::new(104.0, 64.0),
        Point::new(64.0, 24.0),
        Point::new(64.0, 104.0),
        Point::new(34.0, 34.0),
        Point::new(94.0, 94.0),
    ];
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_points_with_mode(PointMode::Lines, three_lines.to_vec(), &paint_square);
        }),
    );
    assert_channel_near(pixel(&pixels, 64, 64)[1], 128, 2, "triple crossing green");
    // Square cap extends 8 px past x = 104, and 8 px vertically -> (110, 70) is inside.
    assert_channel_near(pixel(&pixels, 110, 70)[1], 128, 2, "square cap corner");
}

/// A single self-intersecting cubic Bezier (`cubic_to` loop) stroked at
/// `alpha = 0.5` reads `128/255` within `2/255` across the loop intersection
/// and tight inner bend (ADR-0481 Confirmation).
#[test]
fn looping_cubic_curve() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg = Paint::fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));

    // Symmetric self-intersecting cubic loop: starts bottom-left, loops up and
    // crosses itself at the centre.
    let mut path = Path::new();
    path.move_to(Point::new(24.0, 104.0));
    path.cubic_to(
        Point::new(148.0, 12.0),
        Point::new(-20.0, 12.0),
        Point::new(104.0, 104.0),
    );
    let paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 16.0).with_shared_edges(true);
    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&path, &paint);
        }),
    );
    // Every non-black interior pixel on the curve must be <= 130 (never doubled to ~192).
    let mut max_red = 0_u8;
    let mut covered_interior = 0_u32;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let r = pixel(&pixels, x, y)[0];
            if r > max_red {
                max_red = r;
            }
            if r.abs_diff(128) <= 2 {
                covered_interior += 1;
            }
        }
    }
    assert!(
        covered_interior > 200,
        "expected substantial stroked curve interior, got {covered_interior} pixels"
    );
    assert!(
        max_red <= 130,
        "self-intersecting cubic loop must not double-blend (max red = {max_red})"
    );
}

/// Tight inner joins, subpixel-thin opaque strokes widened by ADR-0454 §5,
/// opaque `BlendMode::Xor` self-crossing strokes, and dashed strokes with
/// overlapping round caps each cover every sample once, including under an
/// antialiased `RRect` clip on both dual-source and
/// `without_dual_source_blending` renderers (ADR-0481 Confirmation).
#[test]
fn tight_inner_join_and_overlapping_dash_caps_cover_once() {
    let Some(native) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let portable = pollster::block_on(native.without_dual_source_blending())
        .expect("adapter provides a one-source device");

    let bg = Paint::fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));

    // 1. Tight V-turn with StrokeJoin::Miter and StrokeJoin::Round.
    let mut v_turn = Path::new();
    v_turn.move_to(Point::new(24.0, 24.0));
    v_turn.line_to(Point::new(96.0, 64.0));
    v_turn.line_to(Point::new(24.0, 74.0));
    for join in [StrokeJoin::Miter, StrokeJoin::Round] {
        let paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 24.0)
            .with_shared_edges(true)
            .with_stroke_join(join);
        let pixels = render_pixels(
            &native,
            &scene_from(|c| {
                c.draw_rect(full, &bg);
                c.draw_path(&v_turn, &paint);
            }),
        );
        let max_red = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .max()
            .unwrap_or(0);
        assert!(
            max_red <= 130,
            "tight inner join ({join:?}) must not double-blend (max red = {max_red})"
        );
    }

    // 2. Subpixel-thin opaque stroke widened and alpha-scaled by ADR-0454 §5.
    // Centred on pixel centres (x = 64.5, y = 64.5) so all 4 MSAA samples of
    // both the arm pixel (32, 64) and crossing pixel (64, 64) are covered.
    let mut subpixel_path = Path::new();
    subpixel_path.move_to(Point::new(20.5, 64.5));
    subpixel_path.line_to(Point::new(108.5, 64.5));
    subpixel_path.line_to(Point::new(108.5, 108.5));
    subpixel_path.line_to(Point::new(64.5, 108.5));
    subpixel_path.line_to(Point::new(64.5, 20.5));
    let subpixel = Paint::stroke(Color::RED, 0.5).with_shared_edges(true);
    let pixels = render_pixels(
        &native,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&subpixel_path, &subpixel);
        }),
    );
    let arm_r = pixel(&pixels, 32, 64)[0];
    let cross_r = pixel(&pixels, 64, 64)[0];
    assert_channel_near(arm_r, 128, 2, "subpixel arm alpha-scaled to 0.5");
    assert_channel_near(cross_r, 128, 2, "subpixel crossing blends once");

    // 3. Opaque BlendMode::Xor self-crossing stroke over opaque blue backdrop.
    let p90 = right_angle_crossing_path();
    let xor_paint = Paint::stroke(Color::RED, 20.0)
        .with_shared_edges(true)
        .with_blend_mode(BlendMode::Xor);
    let pixels = render_pixels(
        &native,
        &scene_from(|c| {
            c.draw_rect(full, &Paint::fill(Color::BLUE));
            c.draw_path(&p90, &xor_paint);
        }),
    );
    // Opaque Xor over opaque backdrop erases both channels to transparent (0, 0, 0, 0).
    // If double-blended, the second Xor over transparent would write opaque red (255, 0, 0, 255).
    assert_eq!(
        pixel(&pixels, 32, 64),
        [0, 0, 0, 0],
        "Xor arm erases to transparent"
    );
    assert_eq!(
        pixel(&pixels, 64, 64),
        [0, 0, 0, 0],
        "Xor crossing erases once (does not double-Xor back to red)"
    );

    // 4. Dashed stroke whose round caps overlap across a short gap.
    let mut dash_line = Path::new();
    dash_line.move_to(Point::new(16.0, 64.0));
    dash_line.line_to(Point::new(112.0, 64.0));
    let mut dash_paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0)
        .with_shared_edges(true)
        .with_stroke_cap(StrokeCap::Round);
    dash_paint.dash_pattern = Some(DashPattern::new(vec![16.0, 4.0], 0.0));
    let pixels = render_pixels(
        &native,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&dash_line, &dash_paint);
        }),
    );
    let max_red = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0])
        .max()
        .unwrap_or(0);
    assert!(
        max_red <= 130,
        "overlapping round dash caps must not double-blend (max red = {max_red})"
    );

    // 5. Under an antialiased RRect clip on BOTH dual-source and one-source
    // renderers, exercising `isolation_pass` with `crop.region` viewport bounds.
    let clip_rrect = RRect::from_rect_circular(Rect::from_xywh(12.0, 12.0, 104.0, 104.0), 16.0);
    let plus_paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0)
        .with_shared_edges(true)
        .with_blend_mode(BlendMode::Plus);
    let clipped_scene = scene_from(|c| {
        c.draw_rect(full, &bg);
        c.save();
        c.clip_rrect_with(clip_rrect, ClipOp::Intersect, Clip::AntiAlias);
        c.draw_path(&p90, &plus_paint);
        c.restore();
    });
    for (name, r) in [("dual-source", &native), ("one-source", &portable)] {
        let pixels = render_pixels(r, &clipped_scene);
        assert_channel_near(
            pixel(&pixels, 32, 64)[0],
            128,
            2,
            &format!("{name} isolated Plus arm"),
        );
        assert_channel_near(
            pixel(&pixels, 64, 64)[0],
            128,
            2,
            &format!("{name} isolated Plus crossing"),
        );
    }
}

/// Red `alpha = 0.5` followed by blue `alpha = 0.5` (with a filled rect between
/// them) composites blue over red in painter's order at their mutual crossing
/// while each stroke's own self-loop stays at `128/255` (ADR-0481 Confirmation).
#[test]
fn two_crossing_translucent_strokes_composite_in_painters_order() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg = Paint::fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));

    // Red self-crossing loop centred at (48, 64).
    let mut red_loop = Path::new();
    red_loop.move_to(Point::new(16.0, 64.0));
    red_loop.line_to(Point::new(96.0, 64.0));
    red_loop.line_to(Point::new(96.0, 100.0));
    red_loop.line_to(Point::new(48.0, 100.0));
    red_loop.line_to(Point::new(48.0, 28.0));

    // Blue self-crossing loop centred at (80, 64), crossing red's horizontal arm at (80, 64).
    let mut blue_loop = Path::new();
    blue_loop.move_to(Point::new(64.0, 64.0));
    blue_loop.line_to(Point::new(112.0, 64.0));
    blue_loop.line_to(Point::new(112.0, 100.0));
    blue_loop.line_to(Point::new(80.0, 100.0));
    blue_loop.line_to(Point::new(80.0, 28.0));

    let red_paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 16.0).with_shared_edges(true);
    let blue_paint = Paint::stroke(Color::rgba(0, 0, 255, 128), 16.0).with_shared_edges(true);

    let pixels = render_pixels(
        &renderer,
        &scene_from(|c| {
            c.draw_rect(full, &bg);
            c.draw_path(&red_loop, &red_paint);
            // A filled rect between the two strokes in the same pass.
            c.draw_rect(
                Rect::from_xywh(4.0, 4.0, 12.0, 12.0),
                &Paint::fill(Color::GREEN),
            );
            c.draw_path(&blue_loop, &blue_paint);
        }),
    );

    // Red's own self-crossing at (48, 64): single coverage -> (128, 0, 0, 255).
    let red_self = pixel(&pixels, 48, 64);
    assert_channel_near(red_self[0], 128, 2, "red self-loop red");
    assert_eq!(red_self[2], 0, "red self-loop blue");

    // Blue's own non-red arm at (80, 36): single coverage -> (0, 0, 128, 255).
    let blue_only = pixel(&pixels, 80, 36);
    assert_eq!(blue_only[0], 0, "blue arm red");
    assert_channel_near(blue_only[2], 128, 2, "blue arm blue");

    // Mutual crossing at (80, 64): blue (0, 0, 128, 128) over red (128, 0, 0, 255)
    // = (128 * 0.5, 0, 128, 255) = (64, 0, 128, 255).
    let mutual = pixel(&pixels, 80, 64);
    assert_channel_near(mutual[0], 64, 3, "blue-over-red mutual crossing red");
    assert_channel_near(mutual[2], 128, 3, "blue-over-red mutual crossing blue");

    // Filled rect between them still rendered.
    assert_eq!(pixel(&pixels, 10, 10), [0, 255, 0, 255]);
}

/// Opaque `SrcOver`, `Src`, and `Clear` self-crossing strokes and
/// `PointMode::Lines` open `1` render pass and record `0` `Depth16Unorm`
/// entries in `PassAttachments` (ADR-0481 Confirmation).
#[test]
fn opaque_strokes_open_no_extra_pass_and_take_no_depth_attachment() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("opaque strokes depth")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    let (target_tex, _target_view) = crate::tests::support::create_sampleable_target(
        &device,
        "opaque strokes target",
        SIDE,
        SIDE,
        FORMAT,
    );
    let p90 = right_angle_crossing_path();
    let lines = [
        Point::new(16.0, 64.0),
        Point::new(112.0, 64.0),
        Point::new(64.0, 16.0),
        Point::new(64.0, 112.0),
    ];

    // Opaque SrcOver stroke + opaque PointMode::Lines share 1 render pass and 0 depth entries.
    painter.begin_frame().expect("frame begins");
    painter.draw_path(
        &p90,
        &Paint::stroke(Color::RED, 16.0).with_shared_edges(true),
    );
    for &[a, b] in lines.as_chunks::<2>().0 {
        painter.draw_line(
            a,
            b,
            &Paint::stroke(Color::GREEN, 16.0).with_shared_edges(true),
        );
    }
    let mut encoder = FrameEncoder::new(&device, Some("opaque strokes"));
    painter
        .render_to_texture_with_load(
            &target_tex,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &mut encoder,
        )
        .expect("render succeeds");
    let work = encoder.work();
    painter.submit_encoder(encoder).expect("submit succeeds");
    painter.finish_frame();
    assert_eq!(work.render_passes, 1, "opaque SrcOver strokes use 1 pass");
    assert_eq!(
        painter
            .pass_attachments()
            .entries_of(wgpu::TextureFormat::Depth16Unorm),
        0,
        "opaque SrcOver strokes allocate 0 Depth16Unorm entries"
    );

    // Opaque Src and Clear self-crossing strokes also allocate 0 Depth16Unorm entries.
    for mode in [BlendMode::Src, BlendMode::Clear] {
        painter.begin_frame().expect("frame begins");
        painter.draw_path(
            &p90,
            &Paint::stroke(Color::RED, 16.0)
                .with_shared_edges(true)
                .with_blend_mode(mode),
        );
        let mut encoder = FrameEncoder::new(&device, Some("opaque idempotent mode"));
        painter
            .render_to_texture_with_load(
                &target_tex,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("render succeeds");
        painter.submit_encoder(encoder).expect("submit succeeds");
        painter.finish_frame();
        assert_eq!(
            painter
                .pass_attachments()
                .entries_of(wgpu::TextureFormat::Depth16Unorm),
            0,
            "opaque {mode:?} stroke allocates 0 Depth16Unorm entries"
        );
    }
}

/// `100` translucent strokes interleaved with rects and fills draw in `1`
/// four-sample render pass and reuse `1` `Depth16Unorm` entry across frames;
/// and `DrawSegment::record_run` / `ordered::pass_end` over `65_536`
/// single-coverage batches splits into two `RecordedRun`s and two passes of
/// `65_535` and `1` steps without overflow (ADR-0481 Confirmation).
#[test]
fn translucent_strokes_share_their_content_pass() {
    // 1. Unit test of the 65,535-step cap in `DrawSegment::record_run` and `ordered::pass_end`.
    {
        let device = crate::tests::support::noop_device();
        let mut segment = DrawSegment::new();
        let chain = crate::record::clip_chain::ClipChain::default();
        let clip = crate::record::clip_slot::ClipSlot::NONE;
        for i in 0..65_536_u32 {
            segment.push_tess_batch(
                TessellatedBatch {
                    pipeline_key: PipelineKey::alpha_blend(),
                    scissor: None,
                    index_start: i * 3,
                    index_count: 3,
                    clip,
                    single_coverage: SingleCoverage::Required,
                    edges: TessEdges::Free,
                },
                &chain,
                None,
            );
        }
        assert_eq!(
            segment.runs.len(),
            2,
            "65,536 single-coverage batches split into two RecordedRuns"
        );
        assert_eq!(segment.runs[0].single_coverage_steps, u16::MAX);
        assert_eq!(segment.runs[1].single_coverage_steps, 1);

        let first_end = crate::replay::flush::ordered::pass_end(&device, &segment, 0);
        assert_eq!(first_end, 1, "first pass takes the 65,535-step run");
        let second_end = crate::replay::flush::ordered::pass_end(&device, &segment, first_end);
        assert_eq!(second_end, 2, "second pass takes the remaining 1-step run");
    }

    // 2. GPU test: 100 translucent strokes interleaved with rects and fills in 1 pass.
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("100 translucent strokes")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    let (target_tex, _target_view) = crate::tests::support::create_sampleable_target(
        &device,
        "100 strokes target",
        SIDE,
        SIDE,
        FORMAT,
    );
    let p90 = right_angle_crossing_path();
    let stroke_paint = Paint::stroke(Color::rgba(255, 0, 0, 128), 8.0).with_shared_edges(true);
    let fill_paint = Paint::fill(Color::rgba(0, 255, 0, 128));

    let draw_100 = |painter: &mut FramePainter| {
        painter.begin_frame().expect("frame begins");
        for i in 0..100_u32 {
            let x = f64::from((i % 10) * 10);
            let y = f64::from((i / 10) * 10);
            painter.draw_rect(Rect::from_xywh(x, y, 8.0, 8.0), &fill_paint);
            painter.draw_path(&p90, &stroke_paint);
        }
        let mut encoder = FrameEncoder::new(&device, Some("100 translucent strokes"));
        painter
            .render_to_texture_with_load(
                &target_tex,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("render succeeds");
        let work = encoder.work();
        painter.submit_encoder(encoder).expect("submit succeeds");
        painter.finish_frame();
        work
    };

    let work1 = draw_100(&mut painter);
    assert_eq!(work1.render_passes, 1, "100 strokes share 1 render pass");
    assert_eq!(work1.multisample_passes, 1, "1 four-sample pass");
    assert_eq!(
        painter
            .pass_attachments()
            .entries_of(wgpu::TextureFormat::Depth16Unorm),
        1,
        "exactly 1 Depth16Unorm entry created"
    );

    let work2 = draw_100(&mut painter);
    assert_eq!(work2.render_passes, 1);
    assert_eq!(
        painter
            .pass_attachments()
            .entries_of(wgpu::TextureFormat::Depth16Unorm),
        1,
        "same Depth16Unorm entry reused across frames"
    );
}

/// Under budgets where 4-sample colour + 4-sample depth exceeds
/// `MemoryLedger::hard_limit()` (creating zero stranded 4-sample colour textures
/// and falling back to 1-sample depth, still single-coverage) and where
/// 1-sample depth also exceeds the hard limit
/// (`CountedPass::depth_use() == DepthUse::Absent`, binding depth-free
/// pipelines), the frame presents and counts `GpuWork::sample_downgrades`
/// (ADR-0481 Confirmation).
#[test]
fn stroke_depth_hard_limit_downgrades_without_dropping_the_frame() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("stroke depth hard limit")
    else {
        return;
    };
    let domain = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut resources = GpuResources::new(domain);
    let mut pipelines = crate::tests::support::pipeline_set(&device, FORMAT);
    let (target_tex, target_view) = crate::tests::support::create_sampleable_target(
        &device,
        "hard limit target",
        SIDE,
        SIDE,
        FORMAT,
    );
    let target = RenderTarget::sampleable(&target_view, &target_tex);

    // For 128x128:
    // - 4x RGBA8 = 128 * 128 * 4 * 4 = 262,144 B
    // - 4x Depth16Unorm = 128 * 128 * 2 * 4 = 131,072 B
    // - 4x pair = 393,216 B
    // - 1x Depth16Unorm = 128 * 128 * 2 = 32,768 B
    // MemoryLedger hard_limit = 4 * explicit_budget.
    // Step 1: explicit_budget = 80,000 B -> hard_limit = 320,000 B:
    //   refuses 4x pair (393,216 B), admits 1x Depth16Unorm (32,768 B).
    resources
        .memory_ledger_mut()
        .set_explicit_budget(Some(80_000));
    {
        let mut encoder = FrameEncoder::new(&device, Some("step 1 downgrade"));
        let (samples, depth) = {
            let pass = target
                .begin_pass(
                    &mut encoder,
                    PassGpu {
                        device: &device,
                        pipelines: &mut pipelines,
                        resources: &mut resources,
                    },
                    "step 1",
                    TessellatedEdges::Present,
                    DepthUse::Strokes,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                )
                .expect("pass opens at 1-sample with depth");
            (pass.samples(), pass.depth_use())
        };
        assert_eq!(samples, Samples::One);
        assert_eq!(depth, DepthUse::Strokes);
        assert_eq!(encoder.work().sample_downgrades, 1);
        assert_eq!(
            resources.pass_attachments().entries_of(FORMAT),
            0,
            "atomic admission creates zero stranded 4-sample colour textures"
        );
        assert_eq!(
            resources
                .pass_attachments()
                .entries_of(wgpu::TextureFormat::Depth16Unorm),
            1
        );
        queue.submit(encoder.finish());
    }

    // Step 2: fresh resources with explicit_budget = 4,000 B -> hard_limit = 16,000 B:
    //   refuses both 4x pair AND 1x Depth16Unorm (32,768 B) -> opens (One, Absent).
    let domain2 = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut resources2 = GpuResources::new(domain2);
    resources2
        .memory_ledger_mut()
        .set_explicit_budget(Some(4_000));
    {
        let mut encoder = FrameEncoder::new(&device, Some("step 2 downgrade"));
        let (samples, depth) = {
            let pass = target
                .begin_pass(
                    &mut encoder,
                    PassGpu {
                        device: &device,
                        pipelines: &mut pipelines,
                        resources: &mut resources2,
                    },
                    "step 2",
                    TessellatedEdges::Present,
                    DepthUse::Strokes,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                )
                .expect("pass opens depth-free without dropping the frame");
            (pass.samples(), pass.depth_use())
        };
        assert_eq!(samples, Samples::One);
        assert_eq!(depth, DepthUse::Absent);
        assert_eq!(encoder.work().sample_downgrades, 1);
        assert_eq!(
            resources2
                .pass_attachments()
                .entries_of(wgpu::TextureFormat::Depth16Unorm),
            0
        );
        queue.submit(encoder.finish());
    }

    // End-to-end readback at Step 1 (1-sample with Depth16Unorm): crossing still reads 128/255.
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIDE, SIDE),
    );
    painter.memory_mut().set_explicit_budget(Some(80_000));
    let p90 = right_angle_crossing_path();
    painter.begin_frame().expect("frame begins");
    painter.draw_path(
        &p90,
        &Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0).with_shared_edges(true),
    );
    let mut encoder = FrameEncoder::new(&device, Some("1-sample single-coverage readback"));
    painter
        .render_to_texture_with_load(
            &target_tex,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &mut encoder,
        )
        .expect("1-sample depth render succeeds");
    assert_eq!(encoder.work().sample_downgrades, 1);
    painter.submit_encoder(encoder).expect("submit succeeds");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_pixels(&device, &queue, &target_tex, SIDE, SIDE);
    assert_channel_near(
        pixels[(64 * SIDE + 64) as usize][0],
        128,
        2,
        "1-sample downgraded stroke preserves single-coverage alpha",
    );
}

/// A partial frame redrawing a self-crossing translucent stroke inside a damage
/// rect opens a rect-sized 4-sample `DepthUse::Strokes` pass and blends the
/// crossing once (ADR-0464, ADR-0481 §3).
#[test]
fn partial_frame_rect_sized_single_coverage_stroke() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("partial single-coverage stroke")
    else {
        return;
    };
    let domain = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let size = (SIDE, SIDE);
    let (surface, surface_view) = crate::tests::support::create_sampleable_target(
        &device,
        "partial stroke surface",
        SIDE,
        SIDE,
        FORMAT,
    );
    let mut painter = FramePainter::with_domain(Arc::clone(&domain), FORMAT, size);
    let mut blitter = SurfaceBlitter::on_domain(Arc::clone(&domain));
    let mut protocol = FrameProtocol::new();

    let run = |protocol: &mut FrameProtocol,
               painter: &mut FramePainter,
               blitter: &mut SurfaceBlitter,
               scene: &Scene,
               damage: DamageRegion| {
        protocol.begin_frame();
        protocol.apply_damage(damage);
        let plan = protocol.plan(true);
        let mut clock = PhaseClock::default();
        let mut steps = SwapchainFrame {
            painter,
            offscreen: blitter,
            output: OutputEncoding::Identity,
            stripes: None,
            scene,
            clear: ClearColor::offscreen(scene.background()),
        };
        let (_, owed) = protocol
            .run(
                plan,
                &domain,
                FrameTarget {
                    output: Some(FrameOutput {
                        view: &surface_view,
                        texture: &surface,
                    }),
                    size,
                    format: FORMAT,
                },
                &mut steps,
                FrameMeasure {
                    timestamps: None,
                    error_scopes: None,
                    clock: &mut clock,
                },
            )
            .expect("frame runs");
        owed.paid();
        plan
    };

    let full = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let bg_scene = scene_from(|c| {
        c.draw_rect(full, &Paint::fill(Color::BLACK));
    });
    let first_plan = run(
        &mut protocol,
        &mut painter,
        &mut blitter,
        &bg_scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert_eq!(first_plan, FramePlan::RetainedFull);

    let p90 = right_angle_crossing_path();
    let stroke_scene = scene_from(|c| {
        c.draw_rect(full, &Paint::fill(Color::BLACK));
        c.draw_path(
            &p90,
            &Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0).with_shared_edges(true),
        );
    });
    let damage_rect = DamageRect::try_enclosing(Rect::from_xywh(10.0, 10.0, 108.0, 108.0), size)
        .expect("finite")
        .expect("non-empty damage rect");
    let partial_plan = run(
        &mut protocol,
        &mut painter,
        &mut blitter,
        &stroke_scene,
        DamageRegion::Region(Region::new(damage_rect)),
    );
    assert!(matches!(partial_plan, FramePlan::RetainedPartial(_)));

    let pixels = crate::tests::support::readback_pixels(&device, &queue, &surface, SIDE, SIDE);
    assert_channel_near(
        pixels[(64 * SIDE + 32) as usize][0],
        128,
        2,
        "partial frame stroke arm",
    );
    assert_channel_near(
        pixels[(64 * SIDE + 64) as usize][0],
        128,
        2,
        "partial frame stroke crossing",
    );
}

/// A stroke isolated under a clip draws at four samples, and at one, counted as a downgrade, where
/// the memory ledger has no room for them: its crossing is blended once either way (ADR-0454 §4).
///
/// Red-check: count no downgrade in `IsolationAttachments::take`.
/// ```diff
/// src/replay/flush/coverage.rs
/// -            encoder.count_sample_downgrade();
/// ```
#[test]
fn an_isolated_stroke_the_ledger_refuses_four_samples_draws_at_one() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("isolation hard limit")
    else {
        return;
    };
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "isolation hard limit target",
        SIDE,
        SIDE,
        FORMAT,
    );
    // The four-sample colour, coverage and depth under the scratches are past the hard limit of
    // 200,000 B, four times the budget, which has room for the scratches and a one-sample depth.
    for (budget, multisample_passes, sample_downgrades) in [(None, 1, 0), (Some(50_000), 0, 1)] {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            FORMAT,
            (SIDE, SIDE),
        );
        painter.memory_mut().set_explicit_budget(budget);
        painter.begin_frame().expect("frame begins");
        // Each cuts an end of the stroke off, and no slot holds the two together.
        for (left, right, radius) in [(14.5, 128.0, 4.0), (0.0, 113.5, 16.0)] {
            painter.clip_rrect(
                RRect::from_rect_circular(Rect::from_ltrb(left, 0.0, right, 128.0), radius),
                Clip::AntiAlias,
            );
        }
        painter.draw_path(
            &right_angle_crossing_path(),
            &Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0)
                .with_shared_edges(true)
                .with_blend_mode(BlendMode::Plus),
        );
        let mut encoder = FrameEncoder::new(&device, Some("isolation hard limit"));
        painter
            .render_to_texture_with_load(
                &texture,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &mut encoder,
            )
            .expect("a refusal costs the samples, not the frame");
        let work = encoder.work();
        assert_eq!(
            (work.multisample_passes, work.sample_downgrades),
            (multisample_passes, sample_downgrades),
            "budget {budget:?}"
        );
        painter.submit_encoder(encoder).expect("submit succeeds");
        painter.finish_frame();
        let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, SIDE, SIDE);
        assert_channel_near(
            pixels[(64 * SIDE + 64) as usize][0],
            128,
            2,
            "the crossing of an isolated stroke",
        );
    }
}
