//! The pipelines a context builds ahead of its frames, and the count of the
//! ones a frame builds itself (ADR-0456).
//!
//! Each test draws offscreen slots of one context and reads
//! `RasterCounters::pipeline_builds` from the frame's report. An offscreen
//! slot orders only its format's first set, so a test that wants a window's
//! warm-up asks for it with `GpuContext::warm_every_key`.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{
    DamageRegion, ExternalSurface, FullReason, Scene, SceneBuilder, SurfaceAccess, SurfaceFormat,
    SurfaceMemory, TextureUpdates, YuvColor, YuvMatrix, YuvRange,
};
use flui_painting::{
    Canvas, FontCollection, TextContext, TextPainter,
    paint::{
        BlendMode, Clip, ClipOp, ColorFilter, FilterQuality, FragmentProgram, Image, ImageRange,
        ImageShader, Paint, Path, Shader, TextureId, TileMode,
    },
    scene3d::{Card3d, CardScene3d},
    styling::{Color, LinearGradient},
    typography::{TextSpan, TextStyle},
};

use super::GpuContext;
use super::tests::{context_or_skip, drawn_frame};
use crate::ProgramDraws;
use crate::device::pipeline_device::PipelineSource;
use crate::executor::{RasterBackend, SlotId, SlotMint};
use crate::pipelines::WarmupScope;
use crate::replay::pipeline_library::PipelineLibrary;
use crate::shaders::keys::PORTER_DUFF_MODES;
use crate::tests::support::half_float_image;

const SIDE: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn full() -> DamageRegion {
    DamageRegion::Full(FullReason::FirstFrame)
}

/// A program an application compiles ahead of the frame that draws it.
fn program() -> FragmentProgram {
    FragmentProgram::try_new(
        "compiled_ahead",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 0.5, 0.0, 1.0);
        }",
        0,
    )
    .expect("a constant colour is a valid fragment program")
}

fn picture(draw: impl FnOnce(&mut Canvas)) -> Scene {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// One square, which the set a first frame draws with holds.
fn plain_scene() -> Scene {
    picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
            &Paint::fill(Color::RED),
        );
    })
}

/// A square under two anti-aliased rounded clips, which no slot holds
/// together: the clip mask's pipeline.
fn clipped_scene() -> Scene {
    picture(|canvas| {
        canvas.save();
        for (offset, side) in [(8.0, 48.0), (12.0, 40.0)] {
            canvas.clip_rrect_with(
                RRect::from_rect_circular(Rect::from_xywh(offset, offset, side, side), 12.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        }
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        canvas.restore();
    })
}

/// Two intersecting cards: the 3D pipelines.
fn card_scene() -> Scene {
    let card = |color: Color, turn: f64| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), &Paint::fill(color));
        Card3d::try_from_picture(
            std::sync::Arc::new(canvas.finish()),
            32.0,
            32.0,
            flui_foundation::geometry::Matrix4::rotation_y(turn.to_radians()),
        )
        .expect("a card of a positive size")
    };
    picture(|canvas| {
        canvas.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
            CardScene3d::new()
                .with_perspective_distance(220.0)
                .with_card(card(Color::RED, 38.0))
                .with_card(card(Color::BLUE, -38.0)),
        );
    })
}

fn gradients() -> [Shader; 3] {
    let colors = vec![Color::RED, Color::BLUE];
    let stops = Some(vec![0.0, 1.0]);
    [
        Shader::LinearGradient {
            from: Offset::new(0.0, 0.0),
            to: Offset::new(16.0, 0.0),
            colors: colors.clone(),
            stops: stops.clone(),
            tile_mode: TileMode::Clamp,
        },
        Shader::RadialGradient {
            center: Offset::new(8.0, 8.0),
            radius: 16.0,
            colors: colors.clone(),
            stops: stops.clone(),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        Shader::SweepGradient {
            center: Offset::new(8.0, 8.0),
            colors,
            stops,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: f64::from(std::f32::consts::TAU),
        },
    ]
}

/// A word in a gradient of its own.
fn draw_gradient_text(canvas: &mut Canvas) {
    let gradient = LinearGradient::horizontal(vec![Color::RED, Color::BLUE]);
    let style = TextStyle::new()
        .with_font_size(14.0)
        .with_gradient(gradient);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled("fill", style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, 100.0)
        .expect("the fixture's text lays out");
    painter.paint(canvas, Offset::new(8.0, 40.0));
}

/// A scene that draws through every cache a pipeline set fills on first
/// use: under each fixed-function blend mode a mesh, an anti-aliased path,
/// the three gradients, an image of each route plain and through a colour filter,
/// and an image shader over a quad and over a mesh; the three kinds of clip
/// mask; the two-plane surface [`lend_nv12_stream`] lends the slot; a text in a gradient at
/// each sample count and beside a stroke with depth; and `program`.
fn every_cache_scene(program: &FragmentProgram) -> Scene {
    let image = Image::from_rgba8(4, 4, vec![255; 4 * 4 * 4]);
    // The sampler reads the texels of the first and the shader walks the second's straight ones
    // (ADR-0501 §1).
    let images = [
        image.clone(),
        half_float_image(4, 4, &[255, 0, 0, 128].repeat(16)),
    ];
    let triangle = || {
        vec![
            Point::new(2.0, 2.0),
            Point::new(14.0, 2.0),
            Point::new(8.0, 14.0),
        ]
    };
    let mut path = Path::new();
    path.move_to(Point::new(2.0, 2.0));
    path.line_to(Point::new(14.0, 3.0));
    path.line_to(Point::new(7.0, 14.0));
    path.close();
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    // The Y'CbCr texture alone in its pass draws at one sample; the path
    // shadow's item closes the segment after it.
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_gradient_text(&mut canvas);
    // A path no analytic shadow fits takes the path shadow's mask and blur.
    canvas.draw_shadow(&path, Color::BLACK, 2.0);
    for mode in PORTER_DUFF_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        canvas.draw_vertices(
            flui_painting::VertexMesh::new(
                flui_painting::paint::VertexMode::Triangles,
                triangle(),
                None,
                None,
                vec![0, 1, 2],
            ),
            flui_painting::paint::VertexBlendMode::Modulate,
            &fill,
        );
        canvas.draw_path(&path, &fill);
        canvas.draw_rect(Rect::from_xywh(0.25, 0.25, 12.5, 12.5), &fill);
        for gradient in gradients() {
            canvas.draw_rect(
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                &fill.clone().with_shader(gradient),
            );
        }
        for image in &images {
            canvas.draw_image(
                image.clone(),
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                Some(&fill),
            );
            canvas.draw_image_filtered(
                image.clone(),
                Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
                ColorFilter::Mode {
                    color: Color::BLUE,
                    blend_mode: BlendMode::Modulate,
                },
                Some(&fill),
            );
        }
        let shader = || {
            Shader::image(ImageShader::from_image(
                image.clone(),
                TileMode::Repeat,
                TileMode::Repeat,
            ))
        };
        canvas.draw_rect(
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            &fill.clone().with_shader(shader()),
        );
        canvas.draw_path(&path, &fill.clone().with_shader(shader()));
        canvas.draw_vertices(
            flui_painting::VertexMesh::new(
                flui_painting::paint::VertexMode::Triangles,
                triangle(),
                Some(vec![Color::WHITE; 3]),
                Some(triangle()),
                vec![0, 1, 2],
            ),
            flui_painting::paint::VertexBlendMode::Modulate,
            &fill.clone().with_shader(shader()),
        );
    }
    let clips: [fn(&mut Canvas); 3] = [
        |canvas| {
            // Thinner than a device pixel, the clip keeps its analytic edge (ADR-0425 §4).
            canvas.clip_rect_with(
                Rect::from_xywh(8.25, 8.5, 0.5, 40.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        },
        |canvas| {
            canvas.clip_rrect_with(
                RRect::from_rect_circular(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 12.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            );
        },
        |canvas| {
            let mut clip = Path::new();
            clip.move_to(Point::new(4.0, 4.0));
            clip.line_to(Point::new(60.0, 10.0));
            clip.line_to(Point::new(30.0, 60.0));
            clip.close();
            canvas.clip_path(&clip);
        },
    ];
    // Under an anti-aliased clip a mode that cannot fold partial coverage
    // into the source alpha draws isolated: a shape, an image and a filtered
    // image.
    let additive = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(BlendMode::Plus);
    canvas.save();
    clips[1](&mut canvas);
    canvas.draw_path(&path, &additive);
    for image in &images {
        canvas.draw_image(
            image.clone(),
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            Some(&additive),
        );
        canvas.draw_image_filtered(
            image.clone(),
            Rect::from_xywh(0.25, 0.25, 12.5, 12.5),
            ColorFilter::Mode {
                color: Color::BLUE,
                blend_mode: BlendMode::Modulate,
            },
            Some(&additive),
        );
    }
    canvas.restore();
    for clip in clips {
        canvas.save();
        clip(&mut canvas);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        canvas.restore();
    }
    canvas.draw_rect(
        Rect::from_xywh(64.0, 64.0, 16.0, 16.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
    );
    // An advanced blend composites through the filter pipelines, which the
    // first set leaves to the list (ADR-0456 §3).
    canvas.draw_rect(
        Rect::from_xywh(16.0, 64.0, 16.0, 16.0),
        &Paint::fill(Color::rgba(0, 128, 255, 200)).with_blend_mode(BlendMode::Multiply),
    );
    // Each kind again beside a path, so its pass draws at four samples
    // (ADR-0454 §1): the four-sample twins of every mode's shape, composite
    // and gradients, and of the Y'CbCr texture.
    let edge = Paint::fill(Color::BLUE);
    for mode in PORTER_DUFF_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        let at = Rect::from_xywh(0.25, 0.25, 12.5, 12.5);
        canvas.draw_path(&path, &edge);
        for gradient in gradients() {
            canvas.draw_rect(at, &fill.clone().with_shader(gradient));
        }
        for image in &images {
            canvas.draw_image(image.clone(), at, Some(&fill));
        }
        canvas.draw_rect(at, &fill);
    }
    canvas.draw_path(&path, &edge);
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_gradient_text(&mut canvas);
    // Each kind again inside a four-sample `StrokeDepth::Present` pass
    // (ADR-0481 §4), plus stroked ImageShader, FragmentProgram and isolated
    // stroke routes.
    let translucent_stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0);
    // Opaque stroke under an anti-aliased clip hits `Shape(Opaque, Four, SingleCoverage)`,
    // `Plus` hits `ShapeIsolation(Present)`, and `Dst` solid + gradients hit their
    // four-sample `SingleCoverage` pipelines on a one-source device (ADR-0481 §1 & §4).
    canvas.save();
    clips[1](&mut canvas);
    canvas.draw_path(&path, &Paint::stroke(Color::RED, 4.0));
    canvas.draw_path(
        &path,
        &Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_blend_mode(BlendMode::Plus),
    );
    let dst_stroke = Paint::stroke(Color::RED, 4.0).with_blend_mode(BlendMode::Dst);
    canvas.draw_path(&path, &dst_stroke);
    for gradient in gradients() {
        canvas.draw_path(&path, &dst_stroke.clone().with_shader(gradient));
    }
    canvas.restore();
    for mode in PORTER_DUFF_MODES {
        let fill = Paint::fill(Color::rgba(255, 0, 0, 128)).with_blend_mode(mode);
        let stroke = Paint::stroke(Color::rgba(255, 0, 0, 128), 4.0).with_blend_mode(mode);
        let at = Rect::from_xywh(0.25, 0.25, 12.5, 12.5);
        // `translucent_stroke` opens a `StrokeDepth::Present` pass; `edge` hits
        // `Shape(Opaque, Four, Passthrough)`.
        canvas.draw_path(&path, &translucent_stroke);
        canvas.draw_path(&path, &edge);
        canvas.draw_path(&path, &fill);
        canvas.draw_path(&path, &stroke);
        for gradient in gradients() {
            canvas.draw_path(&path, &translucent_stroke);
            canvas.draw_rect(at, &fill.clone().with_shader(gradient.clone()));
            canvas.draw_path(&path, &stroke.clone().with_shader(gradient));
        }
        canvas.draw_path(&path, &translucent_stroke);
        for image in &images {
            canvas.draw_image(image.clone(), at, Some(&fill));
        }
        let img_shader = Shader::image(ImageShader::from_image(
            image.clone(),
            TileMode::Repeat,
            TileMode::Repeat,
        ));
        canvas.draw_path(&path, &stroke.clone().with_shader(img_shader));
    }
    canvas.draw_path(
        &path,
        &Paint::stroke(Color::WHITE, 4.0).with_shader(Shader::fragment(program.shader())),
    );
    canvas.draw_path(&path, &translucent_stroke);
    canvas.draw_texture(
        NV12_STREAM,
        Rect::from_xywh(80.0, 64.0, 8.0, 8.0),
        None,
        FilterQuality::Low,
        1.0,
    );
    draw_gradient_text(&mut canvas);
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The texture [`every_cache_scene`] draws, which [`lend_nv12_stream`] fills.
const NV12_STREAM: TextureId = TextureId::new(1);

/// Lends `slot` a two-plane Y'CbCr surface as [`NV12_STREAM`], imported as
/// blank planes: the device of a test shares no memory with a producer.
fn lend_nv12_stream(context: &mut GpuContext, slot: SlotId) {
    context.import_surfaces_through(
        slot,
        crate::resources::external_textures::import::blank_planes,
    );
    let mut updates = TextureUpdates::default();
    updates.surfaces.push((
        NV12_STREAM,
        SurfaceAccess::begin(ExternalSurface::new(
            (4, 4),
            SurfaceFormat::Nv12(YuvColor::new(YuvMatrix::Bt709, YuvRange::Limited)),
            SurfaceMemory::Unbacked,
        )),
    ));
    context
        .apply_slot_textures(slot, updates)
        .expect("the surface is within the device's limits");
}

/// A context on wgpu's no-op backend whose device blends from two sources.
///
/// Its tests count the pipelines a context builds and read no pixel, so they need no GPU: a
/// software rasterizer takes minutes to compile what they count. That a driver takes every
/// pipeline is held by `the_adapter_draws_through_every_cache_with_what_the_worker_built`.
fn two_source_context() -> GpuContext {
    let (mut context, _factory) =
        super::tests::noop_context_with(wgpu::Features::DUAL_SOURCE_BLENDING);
    // The no-op adapter reports no format's capabilities; a real one renders and filters
    // `Rgba16Float`, whose downsampler these tests count.
    context.can_mipmap_wide = true;
    context
}

/// [`two_source_context`] with a slot as [`with_slot`] gives it.
fn context_and_slot() -> (GpuContext, SlotId, SlotMint) {
    with_slot(two_source_context())
}

/// `context` with one offscreen slot of [`FORMAT`] that holds
/// [`NV12_STREAM`].
fn with_slot(mut context: GpuContext) -> (GpuContext, SlotId, SlotMint) {
    let mut mint = SlotMint::default();
    let slot = mint.mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("the slot attaches");
    lend_nv12_stream(&mut context, slot);
    (context, slot, mint)
}

fn builds_of(context: &mut GpuContext, slot: SlotId, scene: &Scene) -> u32 {
    context
        .render(
            slot,
            drawn_frame(),
            scene,
            full(),
            flui_layer::TrackTime::REST,
        )
        .expect("the slot draws");
    context.slot_counters(slot).pipeline_builds
}

/// What ADR-0456 and `docs/gaps.md` state of a format's pipelines
/// on a device that can isolate, filter and blend from two sources: the set
/// a first frame draws with, the pipelines it leaves to first use, and the
/// twelve of those a 3D scene draws with.
const FIRST_SET_PIPELINES: u32 = 23;
/// Deferred pipelines on a two-source device.
const DEFERRED_PIPELINES: u32 = 387;
const SCENE3D_PIPELINES: u32 = 12;
/// Deferred pipelines on a one-source device, where no Porter-Duff modes fold into
/// one pipeline; unclipped `Clear` and `Src` are idempotent there and clipped ones
/// divert to `isolation_pass`, so their four-sample `SingleCoverage` shape pipelines
/// are unreachable (ADR-0456 §2, ADR-0466, ADR-0481 §4).
const ONE_SOURCE_DEFERRED_PIPELINES: u32 = 410;
/// The background clear of a partial frame (ADR-0469): the scenes here are drawn whole.
const PARTIAL_FRAME: u32 = 1;
/// The shapes other than `SrcOver` at one sample: a tessellated shape draws
/// at four samples, so a frame asks for these only in a pass downgraded to
/// one (ADR-0454 §3), which these frames never are. Thirteen modes, seven of
/// which fold into one pipeline where the device blends from two sources
/// (ADR-0456 §2).
const DOWNGRADED_SHAPES: u32 = 7;
const ONE_SOURCE_DOWNGRADED_SHAPES: u32 = 13;
/// Instanced resident-path shape pipelines warmed ahead of time (ADR-0466,
/// ADR-0481 §4): a single cold frame draws baked paths on frame 1 (promotion
/// requires two consecutive ticks), so `every_cache_scene`'s first frame
/// builds none.
const RESIDENT_SHAPES: u32 = 38;
const ONE_SOURCE_RESIDENT_SHAPES: u32 = 60;
/// The tiles of a path's fill under the modes other than `SrcOver` its
/// coverage folds into, at three pairs of sample count and depth each
/// (ADR-0512 §4): the scenes here fill their paths under `SrcOver`, and
/// `every_blend_mode_covers_a_path_edge` draws the others. Five modes, two of
/// which share a pipeline where the device blends from two sources.
const TILE_MODES: u32 = 12;
const ONE_SOURCE_TILE_MODES: u32 = 15;

/// Once a format's whole key space is warmed, the first frame that draws
/// through every cache of the set builds no pipeline: clips, gradients,
/// filtered images, every blend mode, 3D and a precompiled program are all
/// ahead of it.
///
/// The same frames on a context that warmed only the first set build
/// exactly the pipelines the worker's list holds, but for the shapes only a
/// downgraded pass asks for, and the program: the
/// scenes reach every other deferred pipeline, and the list holds none a frame
/// cannot ask for.
///
/// Red-check: order `WarmupScope::FirstFrame` in `warm_every_key` and the
/// frame builds the pipelines itself, as the unwarmed context below does;
/// drop an entry from `PipelineSet::deferred` and the warmed frame builds
/// that one; add an entry no draw reaches and the unwarmed count falls short
/// of the list.
#[test]
fn a_warmed_formats_first_frame_through_every_cache_builds_no_pipeline() {
    let (mut warmed, slot, _mint) = context_and_slot();
    let program = program();
    warmed.warm_every_key(FORMAT);
    warmed
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut warmed, slot, &every_cache_scene(&program)),
        0,
        "every pipeline the frame drew with was built ahead of it"
    );
    assert_eq!(
        builds_of(&mut warmed, slot, &card_scene()),
        0,
        "the 3D pipelines were built ahead of the frame"
    );

    let (mut cold, slot, _mint) = context_and_slot();
    let unwarmed = builds_of(&mut cold, slot, &every_cache_scene(&program));
    let cards = builds_of(&mut cold, slot, &card_scene());
    assert_eq!(cards, SCENE3D_PIPELINES);
    assert_eq!(
        unwarmed + cards,
        DEFERRED_PIPELINES - PARTIAL_FRAME - DOWNGRADED_SHAPES - RESIDENT_SHAPES - TILE_MODES + 2,
        "the unwarmed frames build the worker's whole list, and the program's quad and stroked-mesh pipelines"
    );
}

/// The key space of a device with two blend sources, on the driver of the adapter the tests run
/// on: the worker builds it beside the thread that draws, the driver refuses no pipeline of it,
/// and the frames that reach every cache build nothing. A refusal on the worker's thread fails no
/// frame, so the test reads the device's error log, which also covers the pipelines no scene here
/// draws with.
///
/// The tests around it that only count builds run on wgpu's no-op backend, which compiles
/// nothing. The two that save the driver's pipeline cache run on the adapter as well.
///
/// Red-check: create a pipeline of the key space with three samples and the log names it.
#[test]
fn the_adapter_draws_through_every_cache_with_what_the_worker_built() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let (mut context, slot, _mint) = with_slot(context);
    let program = program();
    context.warm_every_key(FORMAT);
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut context, slot, &every_cache_scene(&program)),
        0
    );
    assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
    assert_eq!(
        context.domain.frame_errors().take_log(),
        Vec::<String>::new(),
        "the driver took every pipeline"
    );
}

/// The context's worker and its frames compile into the device's one store:
/// a warmed format's shaders are each compiled once, and neither a second
/// format's whole key space nor the frames that draw after it compile one.
///
/// Red-check: give the worker (`work`) a `PipelineSource` of its own and the
/// context's store misses what the worker compiled.
#[test]
fn a_worker_and_its_frames_compile_each_shader_once() {
    const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
    let (mut context, slot, _mint) = context_and_slot();
    context.warm_every_key(FORMAT);
    let modules = context.domain.shader_modules().clone();
    let created = modules.created();
    assert_eq!(created, modules.sources());
    context.warm_every_key(SECOND);
    let _ = builds_of(&mut context, slot, &clipped_scene());
    let _ = builds_of(&mut context, slot, &card_scene());
    assert_eq!(modules.created(), created);
}

/// A format a frame has drawn in, whose set the context holds, is still
/// ordered its whole key space when a window names it: the worker grows a
/// copy of the held set, and the frame keeps the program it compiled.
///
/// Red-check: return from `GpuContext::warm_pipelines` when the library
/// holds the format's set and the frame builds the key space itself; hand
/// the worker a plain clone in place of `PipelineSet::to_grow` and its
/// answer is absorbed the same, which
/// `the_copy_a_warm_up_grows_carries_no_program_and_no_count` tells apart.
#[test]
fn a_format_a_frame_drew_in_is_warmed_from_the_set_the_context_holds() {
    let (mut context, slot, _mint) = context_and_slot();
    let program = program();
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut context, slot, &clipped_scene()),
        1,
        "the frame built the clip mask pipeline"
    );

    context.warm_every_key(FORMAT);
    assert_eq!(
        builds_of(&mut context, slot, &every_cache_scene(&program)),
        0
    );
    assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
}

/// A frame that builds a clip mask's pipeline or a 3D scene's pipelines
/// reports them: no site creates a pipeline outside the count.
///
/// Red-check: hand `ClipMaskPipeline::prepare` or `Scene3dPipelines::try_new`
/// a `PipelineDevice::ahead` in place of the set's frame device and the
/// frame reports none.
#[test]
fn a_frame_reports_the_clip_mask_and_3d_pipelines_it_builds() {
    let (mut context, slot, _mint) = context_and_slot();
    assert_eq!(
        builds_of(&mut context, slot, &plain_scene()),
        0,
        "the first set was built ahead of the frame"
    );
    assert_eq!(
        builds_of(&mut context, slot, &clipped_scene()),
        1,
        "the frame built the clip mask pipeline"
    );
    assert_eq!(
        builds_of(&mut context, slot, &clipped_scene()),
        0,
        "and the next frame of it builds none"
    );
    assert_eq!(
        builds_of(&mut context, slot, &card_scene()),
        SCENE3D_PIPELINES
    );
}

/// The first set draws a translucent image of bytes at every quality, its mip chain included,
/// since the sampler reads it premultiplied, with a range or without; one of straight half
/// floats waits for the pipeline that walks its texels and for the one that halves them.
///
/// Red-check: answer `TexelRoute::Walked` for premultiplied texels in `CachedTexture::route`
/// and the first two images build a pipeline; answer `Sampled` for straight ones and the third
/// builds none at `Low`.
#[test]
fn the_first_set_draws_an_image_of_bytes_at_every_quality() {
    let (mut context, slot, _mint) = context_and_slot();
    let bytes = [255, 0, 0, 128].repeat(16);
    let glass = Image::from_rgba8(4, 4, bytes.clone());
    let ranged = glass
        .clone()
        .try_with_range(ImageRange::Hdr)
        .expect("decoded pixels take a range");
    let straight = half_float_image(4, 4, &bytes);
    let builds = [
        (glass, [0, 0, 0]),
        (ranged, [0, 0, 0]),
        (straight, [1, 1, 0]),
    ]
    .map(|(image, expected)| {
        let qualities = [
            FilterQuality::Low,
            FilterQuality::Medium,
            FilterQuality::High,
        ];
        let builds = qualities.map(|quality| {
            let scene = picture(|canvas| {
                canvas.draw_image(
                    image.clone(),
                    Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
                    Some(&Paint::fill(Color::WHITE).with_filter_quality(quality)),
                );
            });
            builds_of(&mut context, slot, &scene)
        });
        (builds, expected)
    });
    for (builds, expected) in builds {
        assert_eq!(builds, expected);
    }
}

/// A painter handed a library keeps each set of it, and its images draw with the mipmap
/// generator the library came with, which the worker goes on building.
///
/// Red-check: leave the library out of `FramePainter::adopt_library` and the painter lacks the
/// second format; leave out the texture cache's generator and the image's chain costs a build.
#[test]
fn a_painter_takes_the_sets_and_the_mipmaps_of_a_library_it_is_handed() {
    const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
    let (mut context, slot, _mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
    let device = context.domain.device().clone();
    let source = PipelineSource::default();
    let library = PipelineLibrary::new(source.ahead(&device), SECOND);
    let worker = library.mipmaps().clone();
    let painter = context.painter.as_mut().expect("a frame made the painter");
    painter.adopt_library(library);
    assert!(painter.pipelines_mut().has(SECOND));
    while worker.warm_next(&device, true) {}

    let straight = half_float_image(4, 4, &[255, 0, 0, 128].repeat(16));
    let scene = picture(|canvas| {
        canvas.draw_image(
            straight,
            Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
            Some(&Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Medium)),
        );
    });
    assert_eq!(
        builds_of(&mut context, slot, &scene),
        1,
        "the walk's pipeline alone: the worker built the downsampler of half floats"
    );
}

/// A second format's set is ordered at the attach that names it and built by
/// the worker: the first frame of the format waits for it and builds none.
///
/// Red-check: return from `GpuContext::warm_pipelines` when the context
/// holds a library and the frame builds the second format's set itself.
#[test]
fn a_second_formats_set_is_built_ahead_of_its_first_frame() {
    let (mut context, rgba, mut mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 0);
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    assert!(
        context.is_warming_up(),
        "the attach orders the second format's set"
    );
    assert_eq!(
        builds_of(&mut context, bgra, &plain_scene()),
        0,
        "the frame took the worker's set"
    );
    assert!(!context.is_warming_up(), "the frame took it");
}

/// A worker that panics building one format's set does not fail the frame
/// of a slot that waits for nothing: that frame draws, the panic is logged
/// and discarded, the frame of the format the worker owed builds its own
/// set, and nothing is ordered from the ended worker again.
///
/// Red-check: resume the worker's panic in `PipelineWarmup::poll` and the
/// first slot's frame unwinds; drop the ended warm-up in
/// `GpuContext::adopt_warmed` and the third slot's attach starts another
/// worker, which owes that slot a set.
#[test]
fn a_worker_panic_fails_no_frame_that_waits_for_nothing() {
    let (mut context, rgba, mut mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 0);
    context.panic_in_next_warmup();
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    // The worker has panicked by the time this returns.
    context.finish_warmup();

    assert_eq!(
        builds_of(&mut context, rgba, &plain_scene()),
        0,
        "the first slot's frame has its pipelines and draws"
    );
    assert!(!context.is_warming_up(), "an ended worker owes nothing");
    assert_eq!(
        builds_of(&mut context, bgra, &plain_scene()),
        FIRST_SET_PIPELINES,
        "the second slot's frame builds the set the worker did not"
    );
    let srgb = mint.mint().expect("a slot id");
    context
        .attach_offscreen(srgb, (SIDE, SIDE), wgpu::TextureFormat::Rgba8UnormSrgb)
        .expect("the third slot attaches");
    assert!(
        !context.is_warming_up(),
        "this device's pipelines are not ordered again"
    );
}

/// Loses the context's library as a torn painter whose drop panics does:
/// the frame of `slot` unwinds, and so does the drop of its painter.
fn lose_the_library(context: &mut GpuContext, slot: SlotId) {
    context.panic_in_next_frame();
    context.panic_in_next_cleanup();
    let mut caught = flui_foundation::panic::FirstPanic::new();
    caught.contain(|| {
        context.render(
            slot,
            drawn_frame(),
            &plain_scene(),
            full(),
            flui_layer::TrackTime::REST,
        )
    });
    flui_foundation::panic::discard_payload(
        caught.into_payload().expect("the frame's panic is resumed"),
    );
    assert!(
        context.painter.is_none() && context.pipelines.is_none(),
        "the library went with the torn painter"
    );
}

/// A library lost with a torn painter comes back from the worker at the
/// scope its format was ordered to: the next frame orders it, waits for it
/// and builds nothing, not even a pipeline the first set leaves to first
/// use, since the worker answers with the set it grew.
///
/// Red-check: return from `GpuContext::warm_pipelines` for a format the
/// worker covers, whatever the context holds, and the frame after the loss
/// builds a library and the clip's pipeline itself; order nothing in
/// `GpuContext::take_painter` and it does the same.
#[test]
fn a_library_lost_at_a_windows_scope_comes_back_grown_from_the_worker() {
    let (mut context, slot, _mint) = context_and_slot();
    context.warm_every_key(FORMAT);
    assert_eq!(builds_of(&mut context, slot, &clipped_scene()), 0);
    lose_the_library(&mut context, slot);

    assert_eq!(
        builds_of(&mut context, slot, &clipped_scene()),
        0,
        "the worker's library holds the set it grew"
    );
    assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
    assert!(!context.is_warming_up(), "the frame took what it ordered");
}

/// After the library is lost, the first frame of another format waits for
/// its own library, although hand-overs of the first format's grown set
/// reach it first: those have no library to go into and are left to the
/// worker, which answers with them when that format's frame orders it.
///
/// Red-check: order nothing in `GpuContext::take_painter` and the first
/// format's frame, whose grown sets found no library to go into, builds
/// the clip's pipeline itself.
#[test]
fn a_frame_waits_for_its_own_library_past_another_formats_grown_sets() {
    let (mut context, rgba, mut mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 0);
    // The first format's grown sets wait to be taken when the library goes.
    context.warm_every_key(FORMAT);
    context.painter = None;
    context.pipelines = None;

    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    assert_eq!(
        builds_of(&mut context, bgra, &plain_scene()),
        0,
        "the frame waited for the library the attach ordered"
    );
    assert_eq!(
        builds_of(&mut context, rgba, &clipped_scene()),
        0,
        "and the first format's frame is answered with its grown set"
    );
}

/// On a device that blends from one source the worker's list is shorter by
/// the gradient pipelines of the modes that device draws isolated, and it
/// is still every pipeline a frame can ask for: warmed, the frames through
/// every cache build none, and unwarmed they build exactly that list.
///
/// Red-check: list `DeferredPipeline::GradientIsolation` in
/// `PipelineSet::deferred` only for a device that blends from two sources
/// and the warmed frame builds the pipelines this device isolates its
/// gradients with.
#[test]
fn a_one_source_devices_key_space_is_every_pipeline_its_frames_ask_for() {
    let two_source = two_source_context();
    let one_source = || {
        let mut context = pollster::block_on(two_source.twin(wgpu::Features::empty()))
            .expect("the adapter gives a second device");
        let slot = SlotMint::default().mint().expect("a slot id");
        context
            .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
            .expect("the slot attaches");
        lend_nv12_stream(&mut context, slot);
        (context, slot)
    };
    let program = program();

    let (mut warmed, slot) = one_source();
    assert!(
        !warmed
            .domain
            .device()
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
    );
    warmed.warm_every_key(FORMAT);
    warmed
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut warmed, slot, &every_cache_scene(&program)),
        0
    );
    assert_eq!(builds_of(&mut warmed, slot, &card_scene()), 0);

    let (mut cold, slot) = one_source();
    let unwarmed = builds_of(&mut cold, slot, &every_cache_scene(&program));
    let cards = builds_of(&mut cold, slot, &card_scene());
    assert_eq!(
        unwarmed + cards,
        ONE_SOURCE_DEFERRED_PIPELINES
            - PARTIAL_FRAME
            - ONE_SOURCE_DOWNGRADED_SHAPES
            - ONE_SOURCE_RESIDENT_SHAPES
            - ONE_SOURCE_TILE_MODES
            + 2,
        "the unwarmed frames build the one-source list, and the program's quad and stroked-mesh pipelines"
    );
}

/// A lost device is ordered no pipelines: it refuses every create, and the
/// device that replaces it orders its own when the context is rebuilt. Nor
/// is a device still being installed, whose request is joined by no worker
/// start: no worker names a pipeline while another thread creates a device.
///
/// Red-check: drop the `is_lost` test from `GpuContext::warm_pipelines` and
/// a worker starts on the lost device and owes its slot a set; drop the
/// `rebuilding` test and one starts on the device under installation.
#[test]
fn a_lost_device_is_ordered_no_pipelines() {
    let (mut context, slot, _mint) = context_and_slot();
    context.join_warmup();
    context.rebuilding = true;
    context.warm_pipelines(wgpu::TextureFormat::Bgra8Unorm, WarmupScope::EveryKey);
    context.warm_slot(slot);
    assert!(
        context.warmup.is_none(),
        "no worker starts while a device is being installed"
    );
    context.rebuilding = false;
    context.domain.mark_lost();
    context.warm_pipelines(wgpu::TextureFormat::Bgra8Unorm, WarmupScope::EveryKey);
    context.warm_slot(slot);
    assert!(
        context.warmup.is_none(),
        "no worker starts on a device that creates nothing"
    );
}

/// Where no worker answers (the OS refused its thread), the library is the
/// frame's own work, and the frame reports every pipeline of it.
///
/// Red-check: build the library in `GpuContext::take_painter` through
/// `PipelineDevice::ahead` and the frame reports none.
#[test]
fn a_frame_that_builds_its_own_library_reports_every_pipeline_of_it() {
    let (mut context, slot, _mint) = context_and_slot();
    // The worker's library goes with the worker, and no other starts.
    context.join_warmup();
    context.refuse_worker_thread();
    assert_eq!(
        builds_of(&mut context, slot, &plain_scene()),
        FIRST_SET_PIPELINES + crate::resources::mipmap::GpuMipmapGenerator::PIPELINES,
        "the frame reports the set and the RGBA8 mipmap downsampler it built"
    );
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
}

/// The worker saves the pipeline cache again as it builds a key space, so
/// the stored cache holds what it built after a format's first set.
///
/// Red-check: drop the save the worker makes after a grown set's hand-over
/// and the one it makes before it waits for its next order, and the value
/// written over the first save stays.
#[test]
fn the_worker_saves_the_pipeline_cache_again_once_the_key_space_is_built() {
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    const OVERWRITTEN: &[u8] = b"written over the first save";
    let storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut context, key)) = super::tests::cached_context_or_skip(&storage) else {
        return;
    };
    context.warm_pipelines(FORMAT, crate::pipelines::WarmupScope::FirstFrame);
    context.finish_warmup();
    assert!(
        storage.contents(&PIPELINE_CACHE).is_some(),
        "the first set's save"
    );
    storage.put(&PIPELINE_CACHE, OVERWRITTEN);

    context.warm_every_key(FORMAT);
    let stored = storage
        .contents(&PIPELINE_CACHE)
        .expect("the storage keeps a value");
    assert_ne!(stored, OVERWRITTEN, "the worker saved again");
    decode(&key, &stored)
        .expect("the stored value is an envelope for this adapter")
        .expect("the envelope holds the cache's data");
}

/// The program alone, over a rectangle under `SrcOver`: the draw a default
/// [`ProgramDraws`] builds for.
fn program_scene(program: &FragmentProgram) -> Scene {
    picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
            &Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader())),
        );
    })
}

/// A registered program keeps its pipelines through a critical memory trim,
/// which lets the pipelines of unregistered programs go, and its
/// registration through a device rebuild: the rebuilt device's worker builds
/// them into the library the next frame waits for (ADR-0456 §1). Once
/// unregistered, the program is the frame's to build again.
///
/// Red-check: clear the registered pipelines in
/// `FragmentProgramPipelines::reclaim` and the frame after the trim builds
/// the program; build nothing for `DeferredPipeline::Programs` in the
/// worker's answer and the frame after the rebuild does; keep the pipelines
/// in `FragmentProgramPipelines::keep_registered` and the frame after the
/// unregistration builds none.
#[test]
fn registered_fragment_program_survives_trim_and_device_rebuild() {
    let (mut context, slot, _mint) = context_and_slot();
    let program = program();
    let scene = program_scene(&program);
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut context, slot, &scene),
        0,
        "the registration built the program ahead of the frame"
    );

    context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert_eq!(
        builds_of(&mut context, slot, &scene),
        0,
        "the trim kept the registered program's pipeline"
    );

    let adapter = context.adapter.clone();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: context.domain.device().features(),
        ..Default::default()
    }))
    .expect("the adapter gives a second device");
    let refused = context.install(adapter, device, queue);
    assert!(refused.is_empty(), "the slot moves to the new device");
    assert_eq!(
        builds_of(&mut context, slot, &scene),
        0,
        "the new device's worker built the program into the library"
    );

    context.unregister_fragment_program(&program);
    assert_eq!(
        builds_of(&mut context, slot, &scene),
        1,
        "an unregistered program is built by the frame that draws it"
    );
}

/// Where no worker builds them, `GpuContext::step_warmup` builds what the
/// sets left to first use in slices: a call with no time to spare builds one
/// entry of the list, the calls end with the list, and a frame through every
/// cache then builds nothing (ADR-0456 §4).
///
/// Red-check: build the whole list in one call and the first call answers
/// `false`; answer before building and the frame builds the key space; skip
/// the formats after the first in `step_warmup` and the second slot's frame
/// builds its set's list.
#[test]
fn step_warmup_drains_deferred_list_in_bounded_slices() {
    let (mut context, slot, mut mint) = context_and_slot();
    context.join_warmup();
    context.refuse_worker_thread();
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()).stroked_mesh(true))
        .expect("the program compiles");
    assert_eq!(
        builds_of(&mut context, slot, &plain_scene()),
        FIRST_SET_PIPELINES + crate::resources::mipmap::GpuMipmapGenerator::PIPELINES,
        "no worker: the frame builds its library"
    );
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    lend_nv12_stream(&mut context, bgra);
    assert_eq!(
        builds_of(&mut context, bgra, &plain_scene()),
        FIRST_SET_PIPELINES,
        "the second format's frame builds its set"
    );

    let mut slices = 0_u32;
    while context.step_warmup(web_time::Duration::ZERO) {
        slices += 1;
        assert!(slices < 1_000, "the list is bounded");
    }
    assert!(slices > 1, "the lists take more than one slice");
    assert!(
        !context.step_warmup(web_time::Duration::from_secs(60)),
        "nothing is left to build"
    );
    for slot in [slot, bgra] {
        assert_eq!(
            builds_of(&mut context, slot, &every_cache_scene(&program)),
            0
        );
        assert_eq!(builds_of(&mut context, slot, &card_scene()), 0);
    }
}

/// While a worker serves the context, `GpuContext::step_warmup` builds
/// nothing and answers `false`; once the worker has panicked, before any
/// frame finds that out, it builds what the sets the context holds left
/// to first use (ADR-0456 §4).
///
/// Red-check: drop the `serves` guard in `step_warmup` and the first call
/// builds; read only the orders channel in `PipelineWarmup::serves` and the
/// call after the panic builds nothing.
#[test]
fn step_warmup_defers_to_a_serving_worker_and_not_to_one_that_panicked() {
    let (mut context, rgba, mut mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, rgba, &plain_scene()), 0);
    assert!(
        !context.step_warmup(web_time::Duration::ZERO),
        "the worker builds what the set left"
    );
    context.panic_in_next_warmup();
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    // The worker has panicked by the time this returns; nothing has polled.
    context.finish_warmup();
    assert!(
        context.step_warmup(web_time::Duration::ZERO),
        "the frame thread builds what the ended worker had not"
    );
}

/// A program registered again with fewer draws keeps only the pipelines
/// the new draws ask for, through a memory trim: the old draws' modes and
/// geometries go with the registration that asked for them (ADR-0456 §1).
///
/// Red-check: retain the registered pipelines by program in
/// `FragmentProgramPipelines::keep_registered` and the trim leaves four.
#[test]
fn a_narrower_registration_lets_go_of_what_it_no_longer_draws() {
    let (mut context, slot, _mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
    let program = program();
    context
        .register_fragment_program(
            ProgramDraws::new(program.clone())
                .blend_modes([BlendMode::SrcOver, BlendMode::Xor])
                .mesh(true),
        )
        .expect("the program compiles");
    assert_eq!(
        context.registered_program_pipelines(),
        4,
        "two modes under two geometries"
    );
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert_eq!(
        context.registered_program_pipelines(),
        1,
        "the rectangle under SrcOver"
    );
    assert_eq!(builds_of(&mut context, slot, &program_scene(&program)), 0);
}

/// Where no worker serves the context, the set of a format first drawn
/// after a registration keeps the registered program's pipeline from the
/// frame that builds it, so a memory trim does not take it (ADR-0456 §1).
///
/// Red-check: build a registered key into the bounded cache in
/// `FragmentProgramPipelines::ensure_fragment_program`, or skip
/// `keep_registered` where `PipelineSet::ensure_fragment_programs` creates
/// the cache, and the frame after the trim builds the program again.
#[test]
fn a_set_made_without_a_worker_keeps_a_registered_program_through_a_trim() {
    let (mut context, slot, mut mint) = context_and_slot();
    context.join_warmup();
    context.refuse_worker_thread();
    let program = program();
    context
        .register_fragment_program(ProgramDraws::new(program.clone()))
        .expect("the program compiles");
    assert!(builds_of(&mut context, slot, &plain_scene()) > 0);
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    let scene = program_scene(&program);
    assert!(
        builds_of(&mut context, bgra, &scene) > 0,
        "the new format's frame builds its set and the program"
    );
    context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert_eq!(
        builds_of(&mut context, bgra, &scene),
        0,
        "the trim kept the program the frame built"
    );
}

/// A context keeps at most `MAX_REGISTERED_PROGRAMS` programs registered:
/// the one past the bound is refused with a typed error and registers
/// nothing, and an unregistration then lets a program in again. An
/// unregistration waits for no set the worker owes.
///
/// Red-check: drop the bound in `Programs::with` and the program past it is
/// built; wait for the owed sets in `GpuContext::unregister_fragment_program`
/// and the context owes nothing after it.
#[test]
fn a_registration_past_the_bound_is_refused_and_an_unregistration_waits_for_nothing() {
    let (mut context, slot, mut mint) = context_and_slot();
    assert_eq!(builds_of(&mut context, slot, &plain_scene()), 0);
    let programs: Vec<FragmentProgram> = (0..crate::MAX_REGISTERED_PROGRAMS)
        .map(|_| program())
        .collect();
    for program in &programs {
        context
            .register_fragment_program(ProgramDraws::new(program.clone()))
            .expect("the list takes programs up to its bound");
    }
    let error = context
        .register_fragment_program(ProgramDraws::new(program()))
        .expect_err("the program past the bound is refused");
    assert!(
        matches!(
            error,
            crate::Error::RegisteredProgramLimit { limit }
                if limit == crate::MAX_REGISTERED_PROGRAMS
        ),
        "{error:?}"
    );
    assert_eq!(
        context.registered_program_pipelines(),
        crate::MAX_REGISTERED_PROGRAMS,
        "the refused program built nothing"
    );

    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    assert!(context.is_warming_up(), "the worker owes the second set");
    context.unregister_fragment_program(&programs[0]);
    assert!(
        context.is_warming_up(),
        "the unregistration took nothing the worker owes"
    );
    assert_eq!(
        context.registered_program_pipelines(),
        crate::MAX_REGISTERED_PROGRAMS - 1
    );
    context
        .register_fragment_program(ProgramDraws::new(program()))
        .expect("an unregistration makes room");
}

/// After a worker panics with built sets still waiting in its channel and no
/// frame having checked out a painter yet, `GpuContext::step_warmup` adopts
/// those sets (stamping the context's current registered programs onto them)
/// before building what remains, and a critical memory trim while no painter
/// exists reclaims unregistered fragment-program pipelines from the kept
/// library.
///
/// Red-check: skip draining `PipelineWarmup::poll` in `step_warmup` and the
/// call with no painter builds nothing (`false`); skip `adopt_programs` in
/// `take_warmed` and `registered_program_pipelines` stays `1` after
/// unregistration; skip `reclaim_fragment_programs` on `self.pipelines` in
/// `give_back_memory` and the draw after the fault and trim builds `0`.
#[test]
fn step_warmup_adopts_queued_sets_with_current_programs_and_trim_reclaims_kept_library() {
    let mut context = two_source_context();
    let mut mint = SlotMint::default();
    let registered = program();
    // Register before any slot attaches so `self.pipelines` stays `None` while
    // the worker builds `rgba`'s `Warmed::Library` and `bgra`'s `Warmed::Set`.
    context
        .register_fragment_program(ProgramDraws::new(registered.clone()))
        .expect("the program compiles");
    let rgba = mint.mint().expect("a slot id");
    context
        .attach_offscreen(rgba, (SIDE, SIDE), FORMAT)
        .expect("the first slot attaches");
    let bgra = mint.mint().expect("a slot id");
    context
        .attach_offscreen(bgra, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("the second slot attaches");
    context.finish_warmup();
    context.unregister_fragment_program(&registered);
    context.panic_in_next_warmup();
    context.warm_pipelines(wgpu::TextureFormat::Rgba16Float, WarmupScope::FirstFrame);
    context.finish_warmup();

    assert!(
        context.step_warmup(web_time::Duration::ZERO),
        "step_warmup adopts the queued library and set when `self.pipelines` is `None`"
    );
    assert_eq!(
        context.registered_program_pipelines(),
        0,
        "adopting the queued library and set stamped the empty registered list onto both"
    );

    // Draw an unregistered program, fault a frame so the painter is torn and
    // its library rests in `self.pipelines`, then run a critical trim.
    let unregistered = program();
    let scene = program_scene(&unregistered);
    assert!(builds_of(&mut context, rgba, &scene) > 0);
    assert_eq!(builds_of(&mut context, rgba, &scene), 0);
    context.fault_next_frame(flui_foundation::GpuFault::Validation);
    let _faulted = context.render(
        rgba,
        drawn_frame(),
        &plain_scene(),
        full(),
        flui_layer::TrackTime::REST,
    );
    context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert!(
        builds_of(&mut context, rgba, &scene) > 0,
        "the critical trim reclaimed the unregistered program while no painter existed"
    );
}

fn vulkan_cached_context(
    storage: &flui_platform::testing::MemoryStorage,
) -> Option<(GpuContext, String)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let key = wgpu::util::pipeline_cache_key(&adapter.get_info())?;
    if !adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return None;
    }
    let mut context = pollster::block_on(GpuContext::on_adapter(
        instance,
        adapter,
        wgpu::Features::DUAL_SOURCE_BLENDING,
    ))
    .ok()?;
    #[expect(
        unsafe_code,
        reason = "the test writes only engine-produced envelopes or a single post-completion sentinel read without loading"
    )]
    // SAFETY: `storage` starts empty and is only passed to `load_pipeline_cache`
    // while empty or holding an engine-written envelope.
    pollster::block_on(unsafe {
        context.load_pipeline_cache(std::sync::Arc::new(storage.clone()))
    });
    Some((context, key))
}

/// A device rebuild reseeds the replacement device's `wgpu::PipelineCache` from
/// the warmed 196-pipeline payload rather than discarding it for a cold cache,
/// so saving the rebuilt device's 23-pipeline first set never wipes the full
/// disk cache; and where no worker thread serves the context, `step_warmup`
/// saves the pipeline cache once on transition to complete (and again only when
/// a newly registered program adds unbuilt work).
///
/// Red-check: start `PipelineStore::restart` cold and `is_pipeline_cache_seeded`
/// after `install` is `Some(false)` (wiping hardware Vulkan's full cache down to
/// the first set); omit the save in `GpuContext::step_warmup` and `storage`
/// stays `None` after `step_warmup` drains.
#[test]
fn device_rebuild_preserves_warmed_pipeline_cache_and_step_warmup_saves_once_on_completion() {
    use crate::pipelines::store::{PIPELINE_CACHE, decode};

    // 1. Non-worker `step_warmup` saves once on transition to complete.
    let stepped_storage = flui_platform::testing::MemoryStorage::new();
    let Some((mut stepped, key)) = vulkan_cached_context(&stepped_storage) else {
        eprintln!("skipping: no Vulkan adapter with PIPELINE_CACHE");
        return;
    };
    stepped.refuse_worker_thread();
    let slot = SlotMint::default().mint().expect("a slot id");
    stepped
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("slot attaches");
    assert!(builds_of(&mut stepped, slot, &plain_scene()) > 0);
    assert!(
        stepped_storage.contents(&PIPELINE_CACHE).is_none(),
        "on-frame builds alone do not write storage"
    );
    assert!(
        stepped.step_warmup(web_time::Duration::ZERO),
        "first slice stops before completion"
    );
    assert!(
        stepped_storage.contents(&PIPELINE_CACHE).is_none(),
        "partial step_warmup does not save before completion"
    );
    while stepped.step_warmup(web_time::Duration::ZERO) {}
    let saved = stepped_storage
        .contents(&PIPELINE_CACHE)
        .expect("step_warmup saves once all deferred pipelines complete");
    decode(&key, &saved)
        .expect("valid envelope for adapter")
        .expect("non-empty cache payload");

    const SENTINEL: &[u8] = b"no redundant post-completion save";
    stepped_storage.put(&PIPELINE_CACHE, SENTINEL);
    assert!(!stepped.step_warmup(web_time::Duration::from_secs(60)));
    assert_eq!(
        stepped_storage.contents(&PIPELINE_CACHE).as_deref(),
        Some(SENTINEL),
        "idle post-completion step_warmup does not save again"
    );

    // Registering a new program wakes `step_warmup` to persist the newly
    // compiled program once, then returns to idle.
    let extra = program();
    stepped
        .register_fragment_program(ProgramDraws::new(extra))
        .expect("program compiles");
    assert!(!stepped.step_warmup(web_time::Duration::from_secs(60)));
    let resaved = stepped_storage
        .contents(&PIPELINE_CACHE)
        .expect("storage holds resaved cache");
    assert_ne!(
        resaved, SENTINEL,
        "new program registration triggers one completion save"
    );
    decode(&key, &resaved)
        .expect("valid resaved envelope")
        .expect("non-empty resaved payload");

    // Drawing an unregistered program compiles it into `fragment_pipelines`
    // without saving storage; promoting that already-compiled pipeline via
    // `register_fragment_program` still marks `unsaved_builds` so `step_warmup`
    // saves once on completion.
    let promoted = program();
    assert_eq!(
        builds_of(&mut stepped, slot, &program_scene(&promoted)),
        1,
        "unregistered program compiles on frame"
    );
    stepped_storage.put(&PIPELINE_CACHE, SENTINEL);
    stepped
        .register_fragment_program(ProgramDraws::new(promoted))
        .expect("promoting already-compiled program succeeds");
    assert!(!stepped.step_warmup(web_time::Duration::from_secs(60)));
    let promoted_saved = stepped_storage
        .contents(&PIPELINE_CACHE)
        .expect("storage holds cache after promoted program registration");
    assert_ne!(
        promoted_saved, SENTINEL,
        "promoting an already-compiled program triggers one completion save"
    );
    decode(&key, &promoted_saved)
        .expect("valid promoted envelope")
        .expect("non-empty promoted payload");

    // 2. Full `EveryKey` warmup survives a device-loss rebuild without being
    // overwritten by a cold 23-pipeline first set.
    let rebuild_storage = flui_platform::testing::MemoryStorage::new();
    let (mut context, rebuild_key) =
        vulkan_cached_context(&rebuild_storage).expect("same Vulkan adapter");
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), FORMAT)
        .expect("slot attaches");
    context.warm_every_key(FORMAT);
    let full_saved = rebuild_storage
        .contents(&PIPELINE_CACHE)
        .expect("EveryKey warmup saved full cache");
    let full_payload_len = decode(&rebuild_key, &full_saved)
        .expect("valid full envelope")
        .expect("full payload")
        .len();

    let adapter = context.adapter.clone();
    let (new_device, new_queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: context.domain.device().features(),
            ..Default::default()
        }))
        .expect("rebuilt Vulkan device");
    assert!(context.install(adapter, new_device, new_queue).is_empty());
    assert_eq!(
        context.is_pipeline_cache_seeded(),
        Some(true),
        "rebuilt device reseeds its pipeline cache from the warmed payload"
    );
    // `install` ordered only `FirstFrame` (23 pipelines) for the offscreen slot;
    // wait for that worker save and verify the full cache was not shrunk.
    context.finish_warmup();
    let after_rebuild = rebuild_storage
        .contents(&PIPELINE_CACHE)
        .expect("rebuilt worker saved cache");
    let after_payload_len = decode(&rebuild_key, &after_rebuild)
        .expect("valid envelope after rebuild")
        .expect("payload after rebuild")
        .len();
    assert!(
        after_payload_len >= full_payload_len,
        "rebuilt FirstFrame save must preserve the {full_payload_len}-byte full cache, got {after_payload_len} bytes"
    );
}

fn wide_mipmap_scene() -> Scene {
    use flui_painting::paint::ImagePixels;

    // Opaque black, so that the image draws with the pipeline of the first set.
    let texels = [0, 0, 0, 0, 0, 0, 0x00, 0x3C].repeat(8 * 8);
    let wide = Image::try_from_pixels(8, 8, texels, ImagePixels::Rgba16Float)
        .expect("8x8 Rgba16Float image");
    let paint = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::High);
    picture(|canvas| {
        canvas.draw_image(wide, Rect::from_xywh(4.0, 4.0, 2.0, 2.0), Some(&paint));
    })
}

/// Uploading and drawing a wide-gamut (`Rgba16Float`) image with generated
/// mipmaps incurs zero mid-frame pipeline builds once deferred warm-up has
/// finished (via the background worker or `step_warmup`), and truthfully counts
/// one `on_frame` build when drawn lazily before deferred warm-up runs
/// (ADR-0456 §5).
///
/// Red-check: build the wide downsampler with `PipelineDevice::ahead` in
/// `GpuMipmapGenerator::encode` and `cold` reports `0`; omit `warm_next` from
/// deferred warm-up and `warmed` and `stepped` report `1`.
#[test]
fn wide_gamut_image_with_mipmaps_builds_no_pipeline_after_warmup_and_counts_when_lazy() {
    let (mut warmed, slot, _mint) = context_and_slot();
    let scene = wide_mipmap_scene();

    warmed.warm_every_key(FORMAT);
    assert_eq!(
        builds_of(&mut warmed, slot, &scene),
        0,
        "worker deferred warm-up pre-built the Rgba16Float mipmap downsampler"
    );

    // When a library already exists on-frame for one format (`Rgba8Unorm`) and
    // a second format (`Bgra8Unorm`) orders `EveryKey` via `WarmupStart::Set`,
    // the worker still shares the library's mipmap generator and warms `wide`.
    let mut second_fmt_ctx = two_source_context();
    let mut mint = SlotMint::default();
    second_fmt_ctx.refuse_worker_thread();
    let first_slot = mint.mint().expect("first slot id");
    second_fmt_ctx
        .attach_offscreen(first_slot, (SIDE, SIDE), FORMAT)
        .expect("first format slot attaches");
    assert!(builds_of(&mut second_fmt_ctx, first_slot, &plain_scene()) > 0);
    second_fmt_ctx.faults.worker_thread_refused = false;
    let bgra_slot = mint.mint().expect("second slot id");
    second_fmt_ctx
        .attach_offscreen(bgra_slot, (SIDE, SIDE), wgpu::TextureFormat::Bgra8Unorm)
        .expect("second format slot attaches");
    second_fmt_ctx.warm_every_key(wgpu::TextureFormat::Bgra8Unorm);
    assert_eq!(
        builds_of(&mut second_fmt_ctx, first_slot, &scene),
        0,
        "WarmupStart::Set EveryKey order warmed the shared Rgba16Float mipmap downsampler"
    );

    let (mut stepped, stepped_slot, _mint) = context_and_slot();
    stepped.join_warmup();
    stepped.refuse_worker_thread();
    assert!(builds_of(&mut stepped, stepped_slot, &plain_scene()) > 0);
    while stepped.step_warmup(web_time::Duration::ZERO) {}
    assert_eq!(
        builds_of(&mut stepped, stepped_slot, &scene),
        0,
        "step_warmup pre-built the Rgba16Float mipmap downsampler"
    );

    let (mut cold, cold_slot, _mint) = context_and_slot();
    assert_eq!(builds_of(&mut cold, cold_slot, &plain_scene()), 0);
    assert_eq!(
        builds_of(&mut cold, cold_slot, &scene),
        1,
        "lazy wide-format mipmap compilation before deferred warm-up is counted in pipeline_builds"
    );
}

/// A fragment program registered through `RasterSender::register_fragment_program`
/// ahead of a window slot's first frame is compiled off-frame and draws on
/// frame 1 of the window slot with `pipeline_builds == 0`.
///
/// Red-check: drop `Lifecycle::RegisterFragmentProgram` handling in
/// `RasterExecutor::step` and the window slot's first frame reports `1` build,
/// matching the unregistered control window below.
#[test]
fn window_slot_draws_executor_registered_fragment_program_on_first_frame_with_zero_builds() {
    use std::sync::Arc;

    use flui_foundation::{
        FrameEpoch, FrameStamp, PresentationAddress, PresentationId, UiRuntimeId,
        geometry::DeviceSize,
    };
    use flui_layer::SceneSnapshot;

    use crate::{
        executor::{
            FrameStatus, RasterCommand, RasterExecutor, SendOutcome, SlotChange, SlotConfig,
            SlotTarget,
        },
        surface::slot::SurfaceOffer,
        testing::{FakeWindow, ScriptedAcquire, ScriptedConfigure},
    };

    let run_first_window_frame = |register_ahead: bool| -> u32 {
        let (mut context, factory) = super::tests::noop_context();
        context.faults.any_surface = true;
        let program = program();
        let scene = program_scene(&program);
        let (mut executor, sender) = RasterExecutor::new(
            context,
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        if register_ahead {
            assert_eq!(
                sender
                    .register_fragment_program(ProgramDraws::new(program))
                    .expect("registration accepted"),
                SendOutcome::Accepted
            );
        }
        let slot = sender.mint_slot().expect("slot id");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let surface = factory
            .create(Arc::new(FakeWindow::new(1)))
            .expect("no-op surface");
        sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Window(surface),
                config: SlotConfig::new(),
            })
            .expect("window slot attach accepted");
        let _ = executor.step();

        {
            let (window, _) = executor
                .backend_mut()
                .window_slot(slot)
                .expect("attached window slot");
            let format = wgpu::TextureFormat::Bgra8Unorm;
            window.offered = Some(Arc::new(SurfaceOffer {
                capabilities: wgpu::SurfaceCapabilities {
                    formats: vec![format],
                    format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                        format,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    }],
                    present_modes: vec![wgpu::PresentMode::Fifo],
                    alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                    usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
                },
                hdr: wgpu::DisplayHdrInfo::default(),
                working_renderable: true,
            }));
            window.configure_script = Some(ScriptedConfigure::refusing(&[]));
            window.acquire_answers = Some(ScriptedAcquire::Success.into());
        }
        executor.backend_mut().warm_slot(slot);
        executor.backend_mut().finish_warmup();

        let SendOutcome::Configured(generation) = sender
            .send(RasterCommand::Configure {
                slot,
                change: SlotChange::Size(DeviceSize::new(64, 64)),
            })
            .expect("window resize accepted")
        else {
            panic!("positive size configures the window slot");
        };
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(address, FrameEpoch::ZERO.next(), generation),
                    full(),
                    scene,
                ),
            })
            .expect("first window frame accepted");
        let _ = executor.step();

        let mut outcomes = Vec::new();
        assert_eq!(sender.drain_outcomes(slot, &mut outcomes), 1);
        assert_eq!(outcomes[0].status, FrameStatus::Presented);
        outcomes[0]
            .counters
            .expect("window frame reports raster counters")
            .pipeline_builds
    };

    assert_eq!(
        run_first_window_frame(true),
        0,
        "pre-registered fragment program draws on frame 1 of a window slot with 0 pipeline builds"
    );
    assert_eq!(
        run_first_window_frame(false),
        1,
        "unregistered control compiles the fragment program on frame 1"
    );
}
